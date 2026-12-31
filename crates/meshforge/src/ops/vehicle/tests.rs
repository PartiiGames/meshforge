//! The vehicle's shape at the ends of every slider, alone and in pairs.

use super::*;
use std::collections::HashMap;

fn sub(a: P3, b: P3) -> [f64; 3] {
    [0, 1, 2].map(|k| f64::from(a[k]) - f64::from(b[k]))
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn tris(o: &VehicleObject) -> usize {
    o.faces.iter().map(|f| f.len() - 2).sum()
}

/// Component of every face.
fn parts(o: &VehicleObject) -> Vec<usize> {
    let mut p: Vec<usize> = (0..o.positions.len()).collect();
    fn root(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for f in &o.faces {
        for w in f.windows(2) {
            let (a, b) = (root(&mut p, w[0] as usize), root(&mut p, w[1] as usize));
            p[a] = b;
        }
    }
    let of = |f: &Vec<u32>, p: &mut Vec<usize>| root(p, f[0] as usize);
    o.faces.iter().map(|f| of(f, &mut p)).collect()
}

/// Closed, outward, no empty faces, finite, normals and UVs sane.
fn sound(o: &VehicleObject, scale: f64, what: &str) {
    let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
    let part = parts(o);
    let mut volume: HashMap<usize, f64> = HashMap::new();
    for p in &o.positions {
        assert!(p.iter().all(|x| x.is_finite()), "{what} {}", o.name);
    }
    for (i, f) in o.faces.iter().enumerate() {
        for k in 0..f.len() {
            let (a, b) = (f[k], f[(k + 1) % f.len()]);
            assert_ne!(a, b);
            assert!(
                edges.insert((a, b), 0).is_none(),
                "{what} {}: edge used twice the same way",
                o.name
            );
        }
        let q = |k: usize| o.positions[f[k] as usize];
        let c = o.positions[part[i]];
        let mut n = [0.0f64; 3];
        for k in 1..f.len() - 1 {
            let t = cross(sub(q(k), q(0)), sub(q(k + 1), q(0)));
            n = [n[0] + t[0], n[1] + t[1], n[2] + t[2]];
            *volume.entry(part[i]).or_default() +=
                dot(sub(q(0), c), cross(sub(q(k), c), sub(q(k + 1), c)));
        }
        let area = 0.5 * dot(n, n).sqrt();
        let tag = o.tags[o.face_tag[i] as usize];
        assert!(
            area > 1e-7 * scale * scale,
            "{what} {} {tag}: face of {area} m2",
            o.name
        );
        assert_eq!(o.uvs[i].len(), f.len());
        for (uv, n1) in o.uvs[i].iter().zip(&o.normals[i]) {
            assert!(uv.iter().all(|x| (0.0..=1.0).contains(x)), "{what} {tag} {uv:?}");
            let l = n1.iter().map(|x| x * x).sum::<f32>();
            assert!((l - 1.0).abs() < 1e-3, "{what} {tag} normal {n1:?}");
            // A flat face's shading normal never turns its back.
            if f.len() == 3 {
                assert!(dot(n, n1.map(f64::from)) > 0.0, "{what} {tag}");
            }
        }
    }
    for &(a, b) in edges.keys() {
        assert!(
            edges.contains_key(&(b, a)),
            "{what} {}: open edge at {:?}",
            o.name,
            o.positions[a as usize]
        );
    }
    for v in volume.values() {
        assert!(*v > 0.0, "{what} {}: a part is inside out", o.name);
    }
}

/// No visible share of the surface has UVs squeezed to a line, at the
/// default sliders and at every corner of them.
#[test]
fn uvs_have_area() {
    let mut wrong = Vec::new();
    for (style, i) in VehicleStyle::ALL.into_iter().flat_map(|s| (0..18).map(move |i| (s, i))) {
        let far = i >= 9;
        let end = |k: usize| ENDS[k][((i % 9 - 1) >> k) & 1];
        let [w, c, r] = if i % 9 == 0 { [1.0; 3] } else { [end(0), end(1), end(2)] };
        let p = VehicleParams {
            far,
            roof_rack: true,
            spoiler: true,
            spare_wheel: true,
            ..with(style, w, c, r)
        };
        for o in vehicle(&p).unwrap() {
            let mut bad: std::collections::BTreeMap<&str, f64> = Default::default();
            let mut all = 0.0;
            for (i, f) in o.faces.iter().enumerate() {
                for k in 1..f.len() - 1 {
                    let q = |k: usize| o.positions[f[k] as usize];
                    let n = cross(sub(q(k), q(0)), sub(q(k + 1), q(0)));
                    let a = 0.5 * dot(n, n).sqrt();
                    all += a;
                    let u = [0, k, k + 1].map(|k| o.uvs[i][k].map(f64::from));
                    let d = (u[1][0] - u[0][0]) * (u[2][1] - u[0][1])
                        - (u[1][1] - u[0][1]) * (u[2][0] - u[0][0]);
                    if d.abs() < 1e-11 {
                        *bad.entry(o.tags[o.face_tag[i] as usize]).or_default() += a;
                    }
                }
            }
            let sum: f64 = bad.values().sum();
            if sum >= 0.003 * all {
                wrong.push(format!("{style:?} {} far {far}, {w} {c} {r}: {sum} of {all} m2: {bad:?}", o.name));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn bounds(o: &VehicleObject) -> (P3, P3) {
    o.positions
        .iter()
        .fold(([f32::MAX; 3], [f32::MIN; 3]), |(l, h), p| {
            (
                [0, 1, 2].map(|k| l[k].min(p[k])),
                [0, 1, 2].map(|k| h[k].max(p[k])),
            )
        })
}

fn whole(p: &VehicleParams, what: &str) -> usize {
    let v = vehicle(p).unwrap();
    let k = p.length.unwrap_or(p.style.length()) / p.style.length();
    assert_eq!(v.len(), 5);
    let l = lay(p);
    for (i, o) in v.iter().enumerate() {
        sound(o, f64::from(k), what);
        let (lo, hi) = bounds(o);
        if i == 0 {
            assert!(lo[1] > p.center[1], "{what}: the body touches the ground");
            continue;
        }
        // On the ground, its axle through the middle of its bounds.
        assert!((lo[1] - p.center[1]).abs() < 1e-3 * k, "{what} {lo:?}");
        let mid = [0, 1, 2].map(|k| 0.5 * (lo[k] + hi[k]));
        assert!((mid[1] - p.center[1] - l.radius((i - 1) / 2) * k).abs() < 1e-3 * k, "{what}");
        let z = p.center[2] + l.s.axle[(i - 1) / 2] * k;
        assert!((mid[2] - z).abs() < 1e-3 * k, "{what} {mid:?} {z}");
        assert_eq!(mid[0] > p.center[0], i % 2 == 1, "{what}: left is +x");
    }
    v.iter().map(tris).sum()
}

const ENDS: [[f32; 2]; 3] = [VEHICLE_WHEEL, VEHICLE_CABIN, VEHICLE_RIDE];

fn with(style: VehicleStyle, w: f32, c: f32, r: f32) -> VehicleParams {
    VehicleParams {
        style,
        wheel_size: w,
        cabin_height: c,
        ride_height: r,
        ..Default::default()
    }
}

/// Every corner of the sliders, with and without the optional parts, near
/// and far, all wheel designs.
#[test]
fn sound_and_inside_its_budget_at_every_corner() {
    let mut wrong = Vec::new();
    for style in VehicleStyle::ALL {
        let (mut most, mut share) = (0, 0.0f64);
        for i in 0..27 {
            let at = |k: usize, j: usize| [ENDS[k][0], 1.0, ENDS[k][1]][j];
            let p = with(style, at(0, i % 3), at(1, i / 3 % 3), at(2, i / 9));
            for m in 0..8u32 {
                let p = VehicleParams {
                    seed: m + i as u32,
                    roof_rack: m & 1 != 0,
                    spoiler: m & 2 != 0,
                    spare_wheel: m & 4 != 0,
                    ..p.clone()
                };
                let what = format!("{p:?}");
                let near = whole(&p, &what);
                if near > 9_900 {
                    wrong.push(format!("{near} triangles: {what}"));
                }
                let far = whole(&VehicleParams { far: true, ..p }, &what);
                if far * 4 > near {
                    wrong.push(format!("far {far} of {near}: {what}"));
                }
                most = most.max(near);
                share = share.max(far as f64 / near as f64);
            }
        }
        println!("{style:?}: at most {most} triangles, far at most {share:.4}");
    }
    assert!(wrong.is_empty(), "{} faults, first: {:#?}", wrong.len(), &wrong[..wrong.len().min(9)]);
}

/// The roof is one sheet: no face of it looks down. A fold at its corners
/// keeps the shell closed but shows as a dark crack.
#[test]
fn the_roof_does_not_fold() {
    let mut bad = Vec::new();
    for (style, i) in VehicleStyle::ALL.into_iter().flat_map(|s| (0..18).map(move |i| (s, i))) {
        let at = |k: usize, j: usize| [ENDS[k][0], 1.0, ENDS[k][1]][j];
        let p = VehicleParams {
            far: i >= 9,
            ..with(style, 1.0, at(1, i % 3), at(2, i / 3 % 3))
        };
        let o = vehicle(&p).unwrap().remove(0);
        let faces = || o.faces.iter().zip(&o.face_tag);
        // The cabin's: a tractor has a slab over it.
        let first = o.face_tag.iter().position(|&t| o.tags[t as usize] == "roof").unwrap();
        let part = parts(&o);
        let same = |i: usize| part[i] == part[first] && o.tags[o.face_tag[i] as usize] == "roof";
        let roof = || faces().enumerate().filter(|(i, _)| same(*i)).map(|(_, (f, _))| f);
        let y = |v: &u32| o.positions[*v as usize][1];
        // The sheet rises 40 mm above its edge.
        let top = roof().flatten().map(y).fold(f32::MIN, f32::max);
        let mut seen = 0;
        for f in roof().filter(|f| f.iter().all(|v| y(v) > top - 0.0405)) {
            seen += 1;
            let q = |k: usize| o.positions[f[k] as usize];
            let n = (1..f.len() - 1).map(|k| cross(sub(q(k), q(0)), sub(q(k + 1), q(0)))[1]);
            if n.clone().any(|y| y <= 0.0) {
                bad.push((style, i, q(0)));
            }
        }
        // (The far bus has three windows a side, a tractor's cab is short.)
        assert!(seen > if style == VehicleStyle::Car { 10 } else { 5 }, "{p:?}: only {seen} faces checked");
    }
    assert!(bad.is_empty(), "{} folded faces: {:?}", bad.len(), &bad[..bad.len().min(4)]);
}

#[test]
fn any_size_and_place() {
    for length in VEHICLE_LENGTH.into_iter().chain([4.6]) {
        for c in [0.0, 499.0, -499.0] {
            let p = VehicleParams {
                length: Some(length),
                center: [c * length, 0.5 * c * length, -c * length],
                roof_rack: true,
                spoiler: true,
                spare_wheel: true,
                ..Default::default()
            };
            let v = vehicle(&p).unwrap();
            let (lo, hi) = bounds(&v[0]);
            let l = hi[2] - lo[2];
            assert!((l / length - 1.0).abs() < 0.02, "{l} of {length}");
            for o in &v {
                assert!(o.positions.iter().flatten().all(|x| x.is_finite()));
                // Neighbouring corners stay apart.
                for f in &o.faces {
                    for k in 0..f.len() {
                        let (a, b) = (f[k], f[(k + 1) % f.len()]);
                        assert_ne!(o.positions[a as usize], o.positions[b as usize], "{p:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn bad_values_name_their_field() {
    let d = VehicleParams::default;
    for (field, p) in [
        ("length", VehicleParams { length: Some(0.01), ..d() }),
        ("length", VehicleParams { length: Some(f32::NAN), ..d() }),
        ("wheel_size", VehicleParams { wheel_size: 3.0, ..d() }),
        ("cabin_height", VehicleParams { cabin_height: f32::INFINITY, ..d() }),
        ("ride_height", VehicleParams { ride_height: -1.0, ..d() }),
        ("center[1]", VehicleParams { center: [0.0, 1e9, 0.0], ..d() }),
    ] {
        assert_eq!(vehicle(&p).unwrap_err().field, field);
        assert_eq!(predict_vehicle_faces(&p), None);
        assert!(vehicle_atlas(&p).is_err());
    }
}

/// No two parts show faces in the same plane over each other: they would
/// flicker.
#[test]
fn no_coplanar_faces_between_parts() {
    let sliders = [(1.0, 1.0, 1.0), (0.75, 1.4, 2.5), (1.35, 0.7, 0.7)];
    let mut wrong = Vec::new();
    for (style, (w, c, r)) in VehicleStyle::ALL.into_iter().flat_map(|s| sliders.map(|k| (s, k))) {
        let p = VehicleParams {
            roof_rack: true,
            spoiler: true,
            spare_wheel: true,
            ..with(style, w, c, r)
        };
        for o in vehicle(&p).unwrap() {
            let part = parts(&o);
            struct Tri {
                p: [P3; 3],
                n: [f64; 3],
                part: usize,
                tag: &'static str,
            }
            let mut t: Vec<Tri> = Vec::new();
            for (i, f) in o.faces.iter().enumerate() {
                for k in 1..f.len() - 1 {
                    let p = [f[0], f[k], f[k + 1]].map(|v| o.positions[v as usize]);
                    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                    let l = dot(n, n).sqrt();
                    if l > 1e-6 {
                        t.push(Tri {
                            p,
                            n: n.map(|x| x / l),
                            part: part[i],
                            tag: o.tags[o.face_tag[i] as usize],
                        });
                    }
                }
            }
            for (i, a) in t.iter().enumerate() {
                for b in &t[i + 1..] {
                    if a.part == b.part || dot(a.n, b.n) < 0.9999 {
                        continue;
                    }
                    let d = |q: P3| dot(sub(q, a.p[0]), a.n).abs();
                    if b.p.iter().any(|&q| d(q) > 2e-4) {
                        continue;
                    }
                    // Separated by an edge of either, in the plane?
                    let apart = |a: &Tri, b: &Tri| {
                        (0..3).any(|k| {
                            let e = sub(a.p[(k + 1) % 3], a.p[k]);
                            let m = cross(e, a.n);
                            let l = dot(m, m).sqrt();
                            b.p.iter().all(|&q| dot(sub(q, a.p[k]), m) / l > -1e-3)
                        })
                    };
                    if !apart(a, b) && !apart(b, a) {
                        wrong.push(format!(
                            "{style:?} {} {} on {} at {:?}, sliders {w} {c} {r}",
                            o.name, a.tag, b.tag, a.p[0]
                        ));
                    }
                }
            }
        }
    }
    wrong.sort();
    wrong.dedup_by_key(|w| w.split(" at ").next().unwrap().to_string());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The front wheels steer 30 degrees either way about their pivots, at any
/// wheel size, near and far, without going through the wheel wells.
#[test]
fn wheels_have_room_to_steer() {
    let (s, k) = shell::sincos(30f32.to_radians());
    let sizes = [VEHICLE_WHEEL[0], 1.0, 1.1, 1.2, VEHICLE_WHEEL[1]];
    // A tractor's wheels stand free.
    let styles = VehicleStyle::ALL.into_iter().filter(|s| *s != VehicleStyle::Tractor);
    for (style, w) in styles.flat_map(|s| sizes.map(|w| (s, w))) {
        for far in [false, true] {
            let p = VehicleParams {
                far,
                ..with(style, w, 1.0, 1.0)
            };
            let v = vehicle(&p).unwrap();
            let deep = lay(&p).well();
            // The wall is where the built well has it.
            let well = v[0].tags.iter().position(|t| *t == "wheel_wells").unwrap();
            let wall = v[0]
                .faces
                .iter()
                .zip(&v[0].face_tag)
                .filter(|(_, &t)| usize::from(t) == well)
                .flat_map(|(f, _)| f.iter().map(|&i| v[0].positions[i as usize][0].abs()))
                .fold(f32::MAX, f32::min);
            assert!((wall - deep).abs() < 1e-5, "{wall} {deep}");
            for (o, side) in [(&v[1], 1.0), (&v[2], -1.0)] {
                let c = o.pivot;
                for q in &o.positions {
                    let d = [q[0] - c[0], q[1] - c[1], q[2] - c[2]];
                    for s in [s, -s] {
                        let x = side * (c[0] + d[0] * k + d[2] * s);
                        assert!(x > deep, "{style:?} wheel_size {w} far {far}: tyre at {x}, well at {deep}");
                    }
                }
            }
        }
    }
}

/// The pivots are the same near and far, to the last bit, and lie on the
/// axles: a wheel turned about its pivot runs true.
#[test]
fn wheels_run_true_about_their_pivots() {
    let sliders = [(0.75, 0.7), (1.0, 1.0), (1.35, 2.5)];
    for (style, (w, r)) in VehicleStyle::ALL.into_iter().flat_map(|s| sliders.map(|k| (s, k))) {
        let near = VehicleParams {
            length: Some(3.1),
            center: [5.0, 0.5, -2.0],
            ..with(style, w, 1.0, r)
        };
        let far = VehicleParams {
            far: true,
            ..near.clone()
        };
        let (a, b) = (vehicle(&near).unwrap(), vehicle(&far).unwrap());
        assert_eq!(a[0].pivot, near.center);
        for (o, f) in a.iter().zip(&b) {
            assert_eq!(o.pivot.map(f32::to_bits), f.pivot.map(f32::to_bits), "{}", o.name);
        }
        for o in a[1..].iter().chain(&b[1..]) {
            // Every reach across the axle is matched on the other side.
            let (lo, hi) = bounds(o);
            for k in [1, 2] {
                assert!((0.5 * (lo[k] + hi[k]) - o.pivot[k]).abs() < 1e-3, "{} {k}", o.name);
            }
            assert!((0.5 * (lo[0] + hi[0]) - o.pivot[0]).abs() < 0.01, "{}", o.name);
        }
    }
}

/// `lowest_vehicle_ride` is where the body stops coming down.
#[test]
fn the_lowest_ride_is_the_lowest() {
    for (w, held) in [(0.75, true), (0.85, true), (0.92, false), (1.0, false), (1.35, false)] {
        let at = |r: f32| {
            let p = with(VehicleStyle::Car, w, 1.0, r);
            (lay(&p).lift, lowest_vehicle_ride(&p))
        };
        let low = at(1.0).1;
        assert_eq!(low > VEHICLE_RIDE[0], held, "{w}: {low}");
        assert!(low <= 0.82, "{w}: {low}");
        assert!((at(low).0 - at(VEHICLE_RIDE[0]).0).abs() < 1e-6, "{w}");
        assert!(at(low + 0.02).0 > at(low).0 + 1e-3, "{w}");
    }
}

#[test]
fn the_picture_is_painted_everywhere_it_is_used() {
    let p = VehicleParams::default();
    let a = vehicle_atlas(&p).unwrap();
    assert_eq!(a.len(), (VEHICLE_ATLAS * VEHICLE_ATLAS) as usize);
    assert_eq!(a, vehicle_atlas(&p).unwrap());
    let m = vehicle_metal();
    assert_eq!(m.len(), (VEHICLE_METAL * VEHICLE_METAL) as usize);
    // Rims are on metal, tyres are not.
    let n = VEHICLE_METAL as f32;
    for o in &vehicle(&p).unwrap()[1..2] {
        for (i, uv) in o.uvs.iter().enumerate() {
            let tag = o.tags[o.face_tag[i] as usize];
            for q in uv {
                let px = (q[1] * n).min(n - 1.0) as usize * VEHICLE_METAL as usize
                    + (q[0] * n).min(n - 1.0) as usize;
                match tag {
                    "brake" => assert!(m[px][2] > 200),
                    "tyre" => assert_eq!(m[px][2], 0),
                    _ => {}
                }
            }
        }
    }
}

/// Sliders between their ends, 200 times.
#[test]
fn sound_anywhere_between() {
    let mut x = 0x2545_f491u32;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    };
    for _ in 0..200 {
        let v: [f32; 3] = std::array::from_fn(|k| {
            let [a, b] = ENDS[k];
            a + (b - a) * (next() % 1001) as f32 / 1000.0
        });
        let bits = next();
        let style = VehicleStyle::ALL[bits as usize % VehicleStyle::ALL.len()];
        let p = VehicleParams {
            seed: bits >> 8,
            roof_rack: bits & 16 != 0,
            spoiler: bits & 32 != 0,
            spare_wheel: bits & 64 != 0,
            far: bits & 128 != 0,
            ..with(style, v[0].min(ENDS[0][1]), v[1].min(ENDS[1][1]), v[2].min(ENDS[2][1]))
        };
        let n = whole(&p, &format!("{p:?}"));
        assert!(n <= if p.far { 2_500 } else { 9_900 }, "{n}: {p:?}");
    }
}
