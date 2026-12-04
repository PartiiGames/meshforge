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
//!   without failing (design §20.10). Regions: `none` (nothing may change), `front-chest` and `belly`
//!   (between the hips' and the `Spine2` joint's heights, in front of the
//!   `Spine` joint, within 0.7 of the shoulders' half span of the midline;
//!   the clavicle pass's own measure: the midline through the `Neck`
//!   joint, the half span from it to that side's arm joint).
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

#[test]
fn locality_vs_ref() {
    let (Some(fs), Ok(rf)) = (files(), std::env::var("LOC_REF")) else { return };
    let region = std::env::var("LOC_REGION").unwrap_or_else(|_| "none".into());
    let mut fails = Vec::new();
    let mask_mode = region == "rule-mask";
    let fail_at = if mask_mode { common::ROW_CHANGE_EPS } else { LOC_FAIL };
    for (label, path) in fs {
        // `rule-mask` (design §20.14): the rows the trunk profile pass
        // changes at the run's `MF_TP` (DIAG hook `MF_TP_MASK_OUT`), matched
        // by rest position; every other body row must stay within
        // ROW_CHANGE_EPS. Rows of shells weighted later by transfer from
        // the body are reported apart, not counted.
        let mut mask: std::collections::HashSet<[i64; 3]> = Default::default();
        // the body shell's rows (the rest are shells weighted after the
        // passes, by transfer from the body)
        let mut body: std::collections::HashSet<[i64; 3]> = Default::default();
        let key = |p: Point3| p.map(|x| (x as f64 * 1e5).round() as i64);
        if mask_mode {
            let tmp = std::env::temp_dir().join(format!("tpmask-{}-{label}", std::process::id()));
            let sd = std::env::var("MF_TP").ok();
            std::env::remove_var("MF_TP");
            std::env::set_var("MF_TP_MASK_OUT", &tmp);
            let _ = solve(&path);
            let read = |m: &mut std::collections::HashSet<[i64; 3]>| {
                for l in std::fs::read_to_string(&tmp).unwrap_or_default().lines() {
                    let a: Vec<f32> = l.split_whitespace().map(|x| x.parse().unwrap()).collect();
                    m.insert(key([a[0], a[1], a[2]]));
                }
            };
            read(&mut mask);
            if let Some(sd) = &sd {
                std::env::set_var("MF_TP", sd);
            }
        }
        let (pos, skel, w) = solve(&path);
        if mask_mode {
            let tmp = std::env::temp_dir().join(format!("tpmask-{}-{label}", std::process::id()));
            for l in std::fs::read_to_string(&tmp).unwrap_or_default().lines() {
                let a: Vec<f32> = l.split_whitespace().map(|x| x.parse().unwrap()).collect();
                mask.insert(key([a[0], a[1], a[2]]));
            }
            std::env::remove_var("MF_TP_MASK_OUT");
            let mut bt = tmp.clone().into_os_string();
            bt.push(".body");
            body.clear();
            for l in std::fs::read_to_string(&bt).unwrap_or_default().lines() {
                let a: Vec<f32> = l.split_whitespace().map(|x| x.parse().unwrap()).collect();
                body.insert(key([a[0], a[1], a[2]]));
            }
            let n = pos.iter().filter(|&&p| mask.contains(&key(p))).count();
            eprintln!("{label}: the trunk profile's mask covers {n} of {} rows ({:.1}%)", pos.len(), 100.0 * n as f32 / pos.len().max(1) as f32);
        }
        let r = read_ref(&PathBuf::from(&rf).join(format!("{label}.txt")));
        assert_eq!(r.len(), w.len(), "{label}: row count differs from the reference");
        let inside: Box<dyn Fn(Point3) -> bool> = match region.as_str() {
            "rule-mask" => Box::new(|p: Point3| mask.contains(&key(p))),
            "none" => Box::new(|_| false),
            "belly" => Box::new(common::belly_region(&skel)),
            "front-chest" => Box::new(front_chest_region(&skel)),
            x => panic!("LOC_REGION {x}: none, belly, front-chest or rule-mask"),
        };
        let (mut inn, mut out, mut big, mut out_max, mut worst) = (0, 0, 0, 0.0f32, None);
        let (mut out_body, mut out_other, mut out_body_max, mut out_other_max, mut body_ex, mut other_ex) = (0, 0, 0.0f32, 0.0f32, None::<usize>, None::<usize>);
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
                big += (d > fail_at) as usize;
                if mask_mode && d > fail_at {
                    if body.contains(&key(pos[v])) {
                        out_body += 1;
                        out_body_max = out_body_max.max(d);
                        if body_ex.is_none() {
                            body_ex = Some(v);
                        }
                    } else {
                        out_other += 1;
                        if other_ex.is_none() || d > out_other_max {
                            other_ex = Some(v);
                        }
                        out_other_max = out_other_max.max(d);
                    }
                }
            }
        }
        let at = worst.map(|v| format!(" at v{v} {:?}", pos[v].map(|x| (x * 100.0).round()))).unwrap_or_default();
        eprintln!(
            "{label}: {inn} rows changed in the {region} region, {out} outside (> 1e-6, reported), {big} outside by more than {fail_at} (fail); largest difference outside {out_max:.1e}{at}"
        );
        if mask_mode && big > 0 {
            let ex = |v: Option<usize>| v.map(|v| format!(" e.g. v{v} {:?} (change {:.3})", pos[v].map(|x| (x * 100.0).round()), common::row_delta(&w[v], &r[v]))).unwrap_or_default();
            eprintln!("{label}:   of the rows outside: {out_body} body-shell rows (largest {out_body_max:.1e}){}, {out_other} rows of other shells (weighted by transfer from the body after the passes; largest {out_other_max:.1e}){}", ex(body_ex), ex(other_ex));
        }
        // with the mask, only body-shell rows count: the other shells'
        // rows follow the body rows under them by design (§20.14.1)
        let failing = if mask_mode { out_body } else { big };
        if failing > 0 {
            fails.push(format!("{label}: {failing} rows changed by more than {fail_at} outside the {region} region (largest {out_max:.3}{at})"));
        }
    }
    assert!(fails.is_empty(), "locality against the reference: {fails:#?}");
}

/// The clavicle pass's reach (design §18, §20.12): the trunk between the
/// arm joints (|x − neck x| below the arm joint's), from a quarter of the
/// way up from the hips joint to the neck to a tenth of that span above
/// the neck joint, front and back (the back cap hands its excess to the
/// spine chain too). The spread-boundary runs change rows only here.
fn front_chest_region(s: &Skeleton) -> impl Fn(Point3) -> bool {
    let j = |n: &str| {
        let b = s.bones.iter().find(|b| b.name.rsplit(':').next() == Some(n)).unwrap_or_else(|| panic!("front-chest region: no {n} joint"));
        [b.bind[12], b.bind[13], b.bind[14]]
    };
    let (hips, la, ra, nk) = (j("Hips"), j("LeftArm"), j("RightArm"), j("Neck"));
    let (cx, span) = (nk[0], nk[1] - hips[1]);
    move |p: Point3| {
        let a = if (p[0] - cx) * (la[0] - cx) > 0.0 { la } else { ra };
        p[1] > hips[1] + 0.25 * span && p[1] < nk[1] + 0.1 * span && (p[0] - cx).abs() < (a[0] - cx).abs()
    }
}
