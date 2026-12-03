//! Locality against a reference build (design §20.10): the default weights
//! on every body and tier we hold, row by row against the same bodies
//! solved by a reference commit (the last build hlab gated), so a change
//! that leaks outside the region it means to touch fails here before hlab
//! sees it.
//!
//! Two steps, both driven by the environment (skipped when unset):
//! - `locality_dump`: solves each GLB of `LOC_FILES` ("label=path,…") and
//!   writes `LOC_OUT/<label>.txt` (the joints' bind positions, then every
//!   row). Run it at the reference commit.
//! - `locality_vs_ref`: solves the same files at this commit and compares
//!   with `LOC_REF/<label>.txt`. Two thresholds, both printed: a row
//!   outside `LOC_REGION` that changed by more than `LOC_FAIL` (0.002 of
//!   weight) fails; the rows outside that changed at all (above
//!   `common::ROW_CHANGE_EPS`, as in every locality check) are reported
//!   without failing (design §20.10). Regions: `none` (nothing may change) and `belly`
//!   (between the hips' and the `Spine2` joint's heights, in front of the
//!   `Spine` joint, within 0.7 of the shoulders' half span of the midline;
//!   the clavicle pass's own measure: the midline through the `Neck`
//!   joint, the half span from it to that side's arm joint), and
//!   `back-armpit` (the arm-root boundary's rows and blend band, design
//!   §20.9). `a+b` joins two.
mod common;
/// A row outside the region may change by at most this much weight
/// (design §20.10: invisible in a bend; the leaks that mattered were
/// 0.02–0.43).
const LOC_FAIL: f32 = 0.002;
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, Influences4, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::io::Write;
use std::path::PathBuf;

fn files() -> Option<Vec<(String, PathBuf)>> {
    let s = std::env::var("LOC_FILES").ok()?;
    Some(
        s.split(',')
            .filter(|x| !x.is_empty())
            .map(|x| {
                let (l, p) = x.split_once('=').expect("LOC_FILES: label=path");
                (l.to_string(), PathBuf::from(p))
            })
            .collect(),
    )
}

fn solve(path: &PathBuf) -> (Vec<Point3>, Skeleton, Vec<Influences4>) {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let (scene, _) = import_with(&bytes, &ImportOptions::default(), None).unwrap();
    let o = scene.objects.iter().find(|o| o.mesh.skin_weights().is_some()).unwrap();
    let skel = scene.skeletons[o.skeleton.unwrap()].clone();
    let m = &o.mesh;
    let mut idx = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len() - 1 {
            idx.extend_from_slice(&[vs[0], vs[t], vs[t + 1]]);
        }
    }
    let pos = m.positions().to_vec();
    let w = auto_weights_with(&TriMeshRef::new(&pos, &idx), &skel, &AutoWeightsOptions::default())
        .unwrap()
        .weights;
    (pos, skel, w)
}

#[test]
fn locality_dump() {
    let (Some(fs), Ok(out)) = (files(), std::env::var("LOC_OUT")) else { return };
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).unwrap();
    for (label, path) in fs {
        let (pos, skel, w) = solve(&path);
        let mut f = std::io::BufWriter::new(std::fs::File::create(out.join(format!("{label}.txt"))).unwrap());
        writeln!(f, "J {}", skel.bones.len()).unwrap();
        for b in &skel.bones {
            writeln!(f, "{} {} {} {}", b.name.replace(' ', "_"), b.bind[12], b.bind[13], b.bind[14]).unwrap();
        }
        writeln!(f, "V {}", pos.len()).unwrap();
        for (v, (j, x)) in w.iter().enumerate() {
            let p = pos[v];
            writeln!(f, "{v} {} {} {} {} {} {} {} {:e} {:e} {:e} {:e}", p[0], p[1], p[2], j[0], j[1], j[2], j[3], x[0], x[1], x[2], x[3]).unwrap();
        }
        eprintln!("locality_dump {label}: {} rows", pos.len());
    }
}

fn read_ref(p: &PathBuf) -> Vec<Influences4> {
    let s = std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let mut it = s.lines();
    let nj: usize = it.next().unwrap()[2..].parse().unwrap();
    let mut it = it.skip(nj);
    let nv: usize = it.next().unwrap()[2..].parse().unwrap();
    it.take(nv)
        .map(|l| {
            let a: Vec<&str> = l.split_whitespace().collect();
            let j = [0, 1, 2, 3].map(|k| a[4 + k].parse::<u16>().unwrap());
            let w = [0, 1, 2, 3].map(|k| a[8 + k].parse::<f32>().unwrap());
            (j, w)
        })
        .collect()
}

fn find(s: &Skeleton, n: &str) -> Option<Point3> {
    let b = s.bones.iter().find(|b| b.name.rsplit(':').next() == Some(n))?;
    Some([b.bind[12], b.bind[13], b.bind[14]])
}

#[test]
fn locality_vs_ref() {
    let (Some(fs), Ok(rf)) = (files(), std::env::var("LOC_REF")) else { return };
    let region = std::env::var("LOC_REGION").unwrap_or_else(|_| "none".into());
    let mut fails = Vec::new();
    for (label, path) in fs {
        let (pos, skel, w) = solve(&path);
        let r = read_ref(&PathBuf::from(&rf).join(format!("{label}.txt")));
        assert_eq!(r.len(), w.len(), "{label}: row count differs from the reference");
        let j = |n| find(&skel, n).unwrap_or_else(|| panic!("{label}: no {n} joint"));
        let parts: Vec<Box<dyn Fn(Point3) -> bool>> = region
            .split('+')
            .map(|r| -> Box<dyn Fn(Point3) -> bool> {
                let (hips, spine, s2, la, ra, nk) =
                    (j("Hips"), j("Spine"), j("Spine2"), j("LeftArm"), j("RightArm"), j("Neck"));
                let (lc, rc) = (j("LeftShoulder"), j("RightShoulder"));
                let cx = nk[0];
                // The side's arm joint and clavicle head; the half span runs
                // from the neck joint to that side's arm joint.
                let side = move |x: f32| if (x - cx) * (la[0] - cx) > 0.0 { (la, lc) } else { (ra, rc) };
                match r {
                    "none" => Box::new(|_| false),
                    "belly" => Box::new(move |p: Point3| {
                        let hs = (side(p[0]).0[0] - cx).abs();
                        p[1] > hips[1] && p[1] < s2[1] && p[2] > spine[2] && (p[0] - cx).abs() < 0.7 * hs
                    }),
                    "back-armpit" => {
                        // The arm-root boundary's rows (design §20.9) and its
                        // blend band: near the trunk's back surface (the
                        // smallest z within 0.3 of the half span of the
                        // midline, by 1 cm of height), 0.5..1.25 of the half
                        // span, from 0.3 clavicle lengths over the arm joint
                        // to 1.6 under the clavicle head.
                        let hs = (la[0] - cx).abs();
                        let mut zb = std::collections::HashMap::<i32, f32>::new();
                        for q in &pos {
                            if (q[0] - cx).abs() < 0.3 * hs {
                                let e = zb.entry((q[1] * 100.0).floor() as i32).or_insert(f32::INFINITY);
                                *e = e.min(q[2]);
                            }
                        }
                        Box::new(move |p: Point3| {
                            let (a, c) = side(p[0]);
                            let l = ((a[0] - c[0]).powi(2) + (a[1] - c[1]).powi(2) + (a[2] - c[2]).powi(2)).sqrt();
                            let xr = (p[0] - cx).abs() / (a[0] - cx).abs();
                            let z0 = zb.get(&((p[1] * 100.0).floor() as i32)).copied().unwrap_or(f32::NEG_INFINITY);
                            (0.5..1.25).contains(&xr) && p[1] < a[1] + 0.3 * l && p[1] > c[1] - 1.6 * l && p[2] < z0 + 0.5 * l
                        })
                    }
                    x => panic!("LOC_REGION {x}: none, belly or back-armpit"),
                }
            })
            .collect();
        let inside = |p: Point3| parts.iter().any(|f| f(p));
        let (mut inn, mut out, mut big, mut out_max, mut worst) = (0, 0, 0, 0.0f32, None);
        for v in 0..w.len() {
            let d = common::row_delta(&w[v], &r[v]);
            if !inside(pos[v]) && d > out_max {
                out_max = d;
                worst = Some(v);
            }
            if !common::row_changed(&w[v], &r[v]) {
                continue;
            }
            if inside(pos[v]) {
                inn += 1;
            } else {
                out += 1;
                big += (d > LOC_FAIL) as usize;
            }
        }
        let at = worst.map(|v| format!(" at v{v} {:?}", pos[v].map(|x| (x * 100.0).round()))).unwrap_or_default();
        eprintln!(
            "{label}: {inn} rows changed in the {region} region, {out} outside (> 1e-6, reported), {big} outside by more than {LOC_FAIL} (fail); largest difference outside {out_max:.1e}{at}"
        );
        if big > 0 {
            fails.push(format!("{label}: {big} rows changed by more than {LOC_FAIL} outside the {region} region (largest {out_max:.3}{at})"));
        }
    }
    assert!(fails.is_empty(), "locality against the reference: {fails:#?}");
}
