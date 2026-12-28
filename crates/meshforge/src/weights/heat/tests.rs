use super::*;

fn cc0(tier: &str) -> Option<(Vec<Point3>, Vec<[u32; 3]>, Skeleton)> {
    let d =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/cc0/makehuman");
    let text = std::fs::read_to_string(d.join(format!("body_{tier}.obj"))).ok()?;
    let mut p = Vec::new();
    let mut t = Vec::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        match f.first() {
            Some(&"v") => p.push([f[1].parse().ok()?, f[2].parse().ok()?, f[3].parse().ok()?]),
            Some(&"f") => t.push([
                f[1].parse::<u32>().ok()? - 1,
                f[2].parse::<u32>().ok()? - 1,
                f[3].parse::<u32>().ok()? - 1,
            ]),
            _ => {}
        }
    }
    let mut s = Skeleton::new();
    for l in std::fs::read_to_string(d.join("skeleton.txt"))
        .ok()?
        .lines()
    {
        if l.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let parent: i32 = f[1].parse().ok()?;
        let mut m = crate::math::MAT4_IDENTITY;
        for k in 0..3 {
            m[12 + k] = f[2 + k].parse().ok()?;
        }
        s.add_bone(f[0], (parent >= 0).then_some(parent as u16), m)
            .ok()?;
    }
    Some((p, t, s))
}

#[test]
fn chain_profile_is_a_partition() {
    let knots = [1.0, 2.0];
    let h = [0.2, 0.1];
    let mut out = Vec::new();
    // Unshifted, and shifted so far that the first blend overlaps the
    // second: still a partition.
    for shift in [None, Some(&[0.95f32, 0.0][..]), Some(&[0.3f32, 0.1][..])] {
        for i in 0..=30 {
            let s = i as f32 * 0.1;
            chain_profile(s, &knots, &h, shift, &mut out);
            assert!(
                (out.iter().sum::<f32>() - 1.0).abs() < 1e-6,
                "{shift:?} {s}: {out:?}"
            );
            assert!(out.iter().all(|&w| (0.0..=1.0).contains(&w)));
        }
    }
    chain_profile(1.0, &knots, &h, None, &mut out);
    assert!((out[0] - 0.5).abs() < 1e-6 && (out[1] - 0.5).abs() < 1e-6);
    chain_profile(1.25, &knots, &h, None, &mut out);
    assert_eq!(out[1], 1.0);
    // A shift moves the 50/50 point: the knuckle itself leans proximal.
    chain_profile(1.0, &knots, &h, Some(&[0.1, 0.0]), &mut out);
    assert!(out[0] > 0.8, "{out:?}");
    chain_profile(1.1, &knots, &h, Some(&[0.1, 0.0]), &mut out);
    assert!((out[0] - 0.5).abs() < 1e-6, "{out:?}");
}

#[test]
fn twist_split_follows_the_ramp() {
    let mut s = Skeleton::with_root("Root");
    let mut m = crate::math::MAT4_IDENTITY;
    let fa = s.add_bone("mixamorig:LeftForeArm", Some(0), m).unwrap();
    m[12] = 1.0;
    let tw = s
        .add_bone("mixamorig:LeftForeArmTwist", Some(fa), m)
        .unwrap();
    m[12] = 2.0;
    s.add_bone("mixamorig:LeftHand", Some(tw), m).unwrap();
    let rig = Rig::new(&s, &default_roles(&s));
    let pos: Vec<Point3> = (0..=10).map(|i| [0.2 * i as f32, 0.3, 0.0]).collect();
    let mut w = SkinWeights::default();
    for _ in &pos {
        w.push(&[Influence {
            bone: fa,
            weight: 1.0,
        }])
        .unwrap();
    }
    twist_pass(&mut w, &pos, &rig, (0.15, 0.85), None);
    for (v, p) in pos.iter().enumerate() {
        let t = p[0] / 2.0;
        let r = ((t - 0.15) / 0.7).clamp(0.0, 1.0);
        let wt: f32 = w
            .get(v)
            .iter()
            .filter(|i| i.bone == tw)
            .map(|i| i.weight)
            .sum();
        assert!((wt - r).abs() < 1e-5, "t {t}: {wt} vs {r}");
    }
}

/// On the CC0 body almost every vertex sees a bone; the rest are toes
/// (separate toes around one ToeBase axis) and the inner mouth.
#[test]
fn cc0_attachment_ratio() {
    let Some((p, t, s)) = cc0("game") else { return };
    let rig = Rig::new(&s, &default_roles(&s));
    let bvh = Bvh::new(&p, &t);
    let un = (0..p.len())
        .filter(|&v| attach_vertex(p[v], p[v], &rig, Some(&bvh), 6, 1.0, 1e-5).h == 0.0)
        .count();
    assert!((un as f32) < 0.08 * p.len() as f32, "{un} of {}", p.len());
}

/// The risky direction of the surface-joint rule (design §20): garments
/// over an UNCUT body that enclose a joint the body also holds deep
/// inside (a helmet over the head, a glove over the hand and fingers, a
/// shoe over the foot and toes) stay garments, weighted by transfer from
/// the body, and never become body shells.
#[test]
fn garments_over_an_uncut_body_stay_transferred() {
    let Some((p0, t0, skel)) = cc0("game") else {
        return;
    };
    let idx0: Vec<u32> = t0.iter().flatten().copied().collect();
    let wd = weld(&TriMeshRef::new(&p0, &idx0), 1e-5);
    let (pos, tris) = (wd.positions.clone(), wd.tris.clone());
    let shells = Shells::new(&pos, &tris);
    let skin = shells.largest().unwrap();
    let rig = Rig::new(&skel, &default_roles(&skel));
    let joint = |n: &str| {
        let j = skel.bones.iter().position(|b| b.name == n).unwrap();
        rig.pos[j]
    };
    let nearest = |p: Point3| -> &str {
        let b = rig
            .bones
            .iter()
            .min_by(|a, b| a.closest(p).1.total_cmp(&b.closest(p).1))
            .unwrap();
        skel.bones[b.joint as usize].name.as_str()
    };
    // Area-weighted vertex normals of the skin.
    let mut nrm = vec![[0f32; 3]; pos.len()];
    for &t in shells.shell_tris(skin) {
        let [a, b, c] = tris[t as usize];
        let f = cross(
            sub(pos[b as usize], pos[a as usize]),
            sub(pos[c as usize], pos[a as usize]),
        );
        for v in [a, b, c] {
            nrm[v as usize] = add(nrm[v as usize], f);
        }
    }
    // (name, key joint, chain name parts, extra radius around the key
    // joint, offset off the skin).
    let garments = [
        ("helmet", "mixamorig:Head", &["Head", "Neck"][..], 0.06, 0.015),
        ("glove", "mixamorig:LeftHand", &["LeftHand"][..], 0.05, 0.004),
        ("shoe", "mixamorig:LeftFoot", &["LeftFoot", "LeftToe"][..], 0.06, 0.008),
    ];
    let (mut gp, mut gt) = (pos.clone(), tris.clone());
    let mut built = Vec::new();
    for (name, key, chain, r, off) in garments {
        let kp = joint(key);
        let inside: Vec<bool> = pos
            .iter()
            .map(|&p| {
                let n = nearest(p);
                chain.iter().any(|c| n.contains(c)) || length(sub(p, kp)) < r
            })
            .collect();
        // The patch of skin under the garment: its largest connected piece
        // (stray bits, such as the inside of the mouth, are no garment).
        let patch: Vec<[u32; 3]> = shells
            .shell_tris(skin)
            .iter()
            .map(|&t| tris[t as usize])
            .filter(|tri| tri.iter().all(|&v| inside[v as usize]))
            .collect();
        let ps = Shells::new(&pos, &patch);
        let keep = ps.largest().unwrap();
        let base = gp.len() as u32;
        let mut map = vec![u32::MAX; pos.len()];
        let mut g_tris = Vec::new();
        for &t in ps.shell_tris(keep) {
            let tri = patch[t as usize];
            g_tris.push(tri.map(|v| {
                if map[v as usize] == u32::MAX {
                    map[v as usize] = gp.len() as u32;
                    let l = length(nrm[v as usize]).max(1e-20);
                    gp.push(add(pos[v as usize], scale(nrm[v as usize], off / l)));
                }
                map[v as usize]
            }));
        }
        // The garment really encloses its key joint.
        let w = winding_number(
            kp,
            &gp,
            &g_tris,
            &(0..g_tris.len() as u32).collect::<Vec<_>>(),
        );
        assert!(w > 0.5, "{name} does not enclose {key} (winding {w})");
        built.push((name, base, gp.len() as u32 - base));
        gt.extend(g_tris);
    }
    let idx: Vec<u32> = gt.iter().flatten().copied().collect();
    let out = auto_weights_with(
        &TriMeshRef::new(&gp, &idx),
        &skel,
        &AutoWeightsOptions::default(),
    )
    .unwrap();
    // Shells are numbered by first triangle: the body's come first.
    let body_shells = shells.count();
    let rep = &out.report.shells;
    assert!(rep.len() > body_shells, "{} shells", rep.len());
    for (i, s) in rep.iter().enumerate().skip(body_shells) {
        assert_ne!(
            s.role,
            ShellRole::Body,
            "garment shell {i} ({} vertices; garments {built:?}) became body",
            s.vertices
        );
        assert_eq!(
            s.method,
            ShellMethod::Transfer,
            "garment shell {i}: {s:?}; all garment shells {:?}",
            &rep[body_shells..]
        );
    }
    let garment_verts: usize = rep.iter().skip(body_shells).map(|s| s.vertices).sum();
    let built_verts: u32 = built.iter().map(|b| b.2).sum();
    assert_eq!(garment_verts, built_verts as usize, "{built:?}");
}

/// One 1:4 midpoint subdivision of a triangle soup (positions only).
fn subdivide_soup(p: &[Point3], t: &[[u32; 3]]) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let mut pos = p.to_vec();
    let mut mid: std::collections::HashMap<(u32, u32), u32> = Default::default();
    let mut m = |a: u32, b: u32, pos: &mut Vec<Point3>| -> u32 {
        let k = (a.min(b), a.max(b));
        *mid.entry(k).or_insert_with(|| {
            pos.push(scale(add(pos[a as usize], pos[b as usize]), 0.5));
            pos.len() as u32 - 1
        })
    };
    let mut out = Vec::with_capacity(t.len() * 4);
    for &[a, b, c] in t {
        let (ab, bc, ca) = (m(a, b, &mut pos), m(b, c, &mut pos), m(c, a, &mut pos));
        out.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
    }
    (pos, out)
}

/// Wall time of the default profile (with the reach cap and the visibility
/// rule) against the 2 s per-body goal, on the CC0 full body and on it
/// subdivided once and twice (a dense test body). Release builds only:
/// run with `--ignored`. The hlab profile (no reach cap) is timed beside it.
#[test]
#[ignore]
fn default_profile_timing() {
    let Some((p, t, s)) = cc0("full") else {
        return;
    };
    let mut bodies = vec![("cc0/full".to_string(), p, t)];
    for k in 1..=2 {
        let (bp, bt) = subdivide_soup(&bodies[k - 1].1, &bodies[k - 1].2);
        bodies.push((format!("cc0/full subdivided x{k}"), bp, bt));
    }
    for (name, p, t) in &bodies {
        let idx: Vec<u32> = t.iter().flatten().copied().collect();
        for (label, o) in [
            ("default", AutoWeightsOptions::default()),
            ("hlab", AutoWeightsOptions::hlab()),
        ] {
            let mut best = f32::INFINITY;
            let mut lap = 0f32;
            for _ in 0..3 {
                let t0 = std::time::Instant::now();
                let out = auto_weights_with(&TriMeshRef::new(p, &idx), &s, &o).unwrap();
                let ms = t0.elapsed().as_secs_f32() * 1e3;
                if ms < best {
                    best = ms;
                    lap = out
                        .report
                        .timings_ms
                        .iter()
                        .filter(|x| x.0 == "locality")
                        .map(|x| x.1)
                        .sum();
                }
            }
            eprintln!(
                "TIMING {name} ({} vertices) {label}: best of 3 {best:.0} ms (reach cap + visibility {lap:.0} ms)",
                p.len()
            );
            if label == "default" && p.len() <= 120_000 {
                assert!(best < 2000.0, "{name}: {best:.0} ms over the 2 s goal");
            }
        }
    }
}

// ------------------------------------------------------------- weight reach

/// The reach report needs the command API (the mannequin) and serde_json.
#[cfg(feature = "command")]
mod reach {
    use super::*;

    /// One reach case: a welded mesh, its skeleton and rig.
    struct ReachCase {
        name: String,
        pos: Vec<Point3>,
        tris: Vec<[u32; 3]>,
        skel: Skeleton,
    }

    /// Per welded vertex its weights by joint, from our solve on the case.
    fn reach_ours(c: &ReachCase, opts: &AutoWeightsOptions) -> Vec<Vec<(u16, f32)>> {
        let idx: Vec<u32> = c.tris.iter().flatten().copied().collect();
        let out = auto_weights_with(
            &TriMeshRef::new(&c.pos, &idx),
            &c.skel,
            opts,
        )
        .unwrap();
        out.weights
            .iter()
            .map(|(j, w)| {
                (0..4)
                    .filter(|&k| w[k] > 0.0)
                    .map(|k| (j[k], w[k]))
                    .collect()
            })
            .collect()
    }

    /// Reach of each joint's weight along the surface: for every vertex with
    /// at least 0.05 of the joint, the edge-path distance from the vertices
    /// whose nearest bone (straight line) is the joint's own. Returns per joint
    /// `(joint, vertices >= 0.05, max, p95, unreachable)`.
    fn reach(c: &ReachCase, rows: &[Vec<(u16, f32)>]) -> Vec<(u16, usize, f32, f32, usize)> {
        let rig = Rig::new(&c.skel, &default_roles(&c.skel));
        let n = c.pos.len();
        let own: Vec<u16> = c
            .pos
            .iter()
            .map(|&p| {
                rig.bones
                    .iter()
                    .min_by(|a, b| a.closest(p).1.total_cmp(&b.closest(p).1))
                    .unwrap()
                    .joint
            })
            .collect();
        let mut adj: Vec<Vec<(u32, f32)>> = vec![Vec::new(); n];
        for t in &c.tris {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let l = length(sub(c.pos[a as usize], c.pos[b as usize]));
                adj[a as usize].push((b, l));
                adj[b as usize].push((a, l));
            }
        }
        let mut out = Vec::new();
        for b in &rig.bones {
            let j = b.joint;
            let hit: Vec<usize> = (0..n)
                .filter(|&v| rows[v].iter().any(|&(x, w)| x == j && w >= 0.05))
                .collect();
            if hit.is_empty() {
                continue;
            }
            // Dijkstra from the joint's own vertices.
            let mut d = vec![f32::INFINITY; n];
            let mut heap = std::collections::BinaryHeap::new();
            for v in 0..n {
                if own[v] == j {
                    d[v] = 0.0;
                    heap.push(std::cmp::Reverse((0u32, v as u32)));
                }
            }
            while let Some(std::cmp::Reverse((dk, v))) = heap.pop() {
                let dv = f32::from_bits(dk);
                if dv > d[v as usize] {
                    continue;
                }
                for &(u, l) in &adj[v as usize] {
                    let nd = dv + l;
                    if nd < d[u as usize] {
                        d[u as usize] = nd;
                        heap.push(std::cmp::Reverse((nd.to_bits(), u)));
                    }
                }
            }
            let mut ds: Vec<f32> = hit
                .iter()
                .map(|&v| d[v])
                .filter(|x| x.is_finite())
                .collect();
            let unreachable = hit.len() - ds.len();
            ds.sort_by(f32::total_cmp);
            let (mx, p95) = if ds.is_empty() {
                (0.0, 0.0)
            } else {
                (ds[ds.len() - 1], ds[(ds.len() - 1) * 95 / 100])
            };
            out.push((j, hit.len(), mx, p95, unreachable));
        }
        out
    }

    fn reach_cases() -> Vec<ReachCase> {
        let mut v = Vec::new();
        for tier in ["phone", "game", "full"] {
            if let Some((p, t, s)) = cc0(tier) {
                let idx: Vec<u32> = t.iter().flatten().copied().collect();
                let wd = weld(&TriMeshRef::new(&p, &idx), 1e-5);
                v.push(ReachCase {
                    name: format!("cc0/{tier}"),
                    pos: wd.positions,
                    tris: wd.tris,
                    skel: s,
                });
            }
        }
        // The mannequin's parts are joined with `boolean`; the CC0 bodies need
        // no more than this module does.
        if cfg!(not(feature = "boolean")) {
            return v;
        }
        // The demo mannequin, per part as the demo weights it.
        let text = include_str!("../../../../../testdata/synth/rig_mannequin.json");
        let mut s = crate::command::Session::new();
        assert!(s.apply_json(text).contains("\"ok\":true"));
        let skel = s.skeleton("rig").unwrap().clone();
        for part in ["shirt", "trousers"] {
            let m = &s.object(part).unwrap().mesh;
            let mut map = vec![u32::MAX; m.vertex_slots()];
            let mut pos = Vec::new();
            for vv in m.vertices() {
                map[vv.index()] = pos.len() as u32;
                pos.push(m.positions()[vv.index()]);
            }
            let idx: Vec<u32> = m
                .to_triangles()
                .into_iter()
                .flatten()
                .map(|i| map[i as usize])
                .collect();
            let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
            v.push(ReachCase {
                name: format!("mannequin/{part}"),
                pos: wd.positions,
                tris: wd.tris,
                skel: skel.clone(),
            });
        }
        v
    }

    fn print_reach(label: &str, c: &ReachCase, r: &[(u16, usize, f32, f32, usize)]) {
        let h = Aabb::from_points(c.pos.iter().copied()).map_or(1.0, |b| b.size()[1]);
        for &(j, n, mx, p95, un) in r {
            eprintln!(
            "REACH {label} {} {} n {n} max {mx:.4} p95 {p95:.4} (of height {:.3} {:.3}) unreachable {un}",
            c.name,
            c.skel.bones[j as usize].name,
            mx / h,
            p95 / h
        );
        }
        let mut p95s: Vec<f32> = r.iter().map(|x| x.3 / h).collect();
        p95s.sort_by(f32::total_cmp);
        let mx = r.iter().map(|x| x.2 / h).fold(0.0, f32::max);
        eprintln!(
        "REACHSUM {label} {} joints {} median-p95 {:.3} max-p95 {:.3} max {:.3} (fractions of height {h:.3})",
        c.name,
        r.len(),
        p95s.get(p95s.len() / 2).copied().unwrap_or(0.0),
        p95s.last().copied().unwrap_or(0.0),
        mx
    );
    }

    /// Blender 5.0.1's automatic weights on the CC0 bodies (bone heat, same
    /// welded meshes and bones; `bench-blender/heat_dump.py`): per joint the
    /// p95 reach in metres, as [`reach`] measures it. Boat run bx_8sskxh2u
    /// (weights-reach 17d8bea, 2026-12-04).
    const BLENDER_REACH_P95: &[(&str, &str, f32)] = &[
        ("cc0/phone", "mixamorig:Hips", 0.1207),
        ("cc0/phone", "mixamorig:Spine", 0.1142),
        ("cc0/phone", "mixamorig:Spine1", 0.1309),
        ("cc0/phone", "mixamorig:Spine2", 0.2012),
        ("cc0/phone", "mixamorig:Neck", 0.2117),
        ("cc0/phone", "mixamorig:Head", 0.1996),
        ("cc0/phone", "Jaw", 0.0579),
        ("cc0/phone", "mixamorig:LeftShoulder", 0.0970),
        ("cc0/phone", "mixamorig:LeftArm", 0.0615),
        ("cc0/phone", "mixamorig:LeftForeArm", 0.0444),
        ("cc0/phone", "mixamorig:LeftHand", 0.0316),
        ("cc0/phone", "mixamorig:LeftHandThumb1", 0.0283),
        ("cc0/phone", "mixamorig:LeftHandThumb2", 0.0179),
        ("cc0/phone", "mixamorig:LeftHandThumb3", 0.0151),
        ("cc0/phone", "mixamorig:LeftHandIndex1", 0.0266),
        ("cc0/phone", "mixamorig:LeftHandIndex2", 0.0276),
        ("cc0/phone", "mixamorig:LeftHandIndex3", 0.0162),
        ("cc0/phone", "mixamorig:LeftHandMiddle1", 0.0165),
        ("cc0/phone", "mixamorig:LeftHandMiddle2", 0.0230),
        ("cc0/phone", "mixamorig:LeftHandMiddle3", 0.0144),
        ("cc0/phone", "mixamorig:LeftHandRing1", 0.0225),
        ("cc0/phone", "mixamorig:LeftHandRing2", 0.0248),
        ("cc0/phone", "mixamorig:LeftHandRing3", 0.0136),
        ("cc0/phone", "mixamorig:LeftHandPinky1", 0.0209),
        ("cc0/phone", "mixamorig:LeftHandPinky2", 0.0167),
        ("cc0/phone", "mixamorig:LeftHandPinky3", 0.0116),
        ("cc0/phone", "mixamorig:LeftUpLeg", 0.1075),
        ("cc0/phone", "mixamorig:LeftLeg", 0.0542),
        ("cc0/phone", "mixamorig:LeftFoot", 0.0400),
        ("cc0/phone", "mixamorig:LeftToeBase", 0.0274),
        ("cc0/phone", "mixamorig:RightShoulder", 0.0891),
        ("cc0/phone", "mixamorig:RightArm", 0.0615),
        ("cc0/phone", "mixamorig:RightForeArm", 0.0444),
        ("cc0/phone", "mixamorig:RightHand", 0.0316),
        ("cc0/phone", "mixamorig:RightHandThumb1", 0.0283),
        ("cc0/phone", "mixamorig:RightHandThumb2", 0.0179),
        ("cc0/phone", "mixamorig:RightHandThumb3", 0.0151),
        ("cc0/phone", "mixamorig:RightHandIndex1", 0.0266),
        ("cc0/phone", "mixamorig:RightHandIndex2", 0.0276),
        ("cc0/phone", "mixamorig:RightHandIndex3", 0.0162),
        ("cc0/phone", "mixamorig:RightHandMiddle1", 0.0165),
        ("cc0/phone", "mixamorig:RightHandMiddle2", 0.0230),
        ("cc0/phone", "mixamorig:RightHandMiddle3", 0.0144),
        ("cc0/phone", "mixamorig:RightHandRing1", 0.0225),
        ("cc0/phone", "mixamorig:RightHandRing2", 0.0248),
        ("cc0/phone", "mixamorig:RightHandRing3", 0.0136),
        ("cc0/phone", "mixamorig:RightHandPinky1", 0.0209),
        ("cc0/phone", "mixamorig:RightHandPinky2", 0.0167),
        ("cc0/phone", "mixamorig:RightHandPinky3", 0.0116),
        ("cc0/phone", "mixamorig:RightUpLeg", 0.1075),
        ("cc0/phone", "mixamorig:RightLeg", 0.0542),
        ("cc0/phone", "mixamorig:RightFoot", 0.0400),
        ("cc0/phone", "mixamorig:RightToeBase", 0.0274),
        ("cc0/game", "mixamorig:Hips", 0.1195),
        ("cc0/game", "mixamorig:Spine", 0.1189),
        ("cc0/game", "mixamorig:Spine1", 0.1308),
        ("cc0/game", "mixamorig:Spine2", 0.1057),
        ("cc0/game", "mixamorig:Neck", 0.1996),
        ("cc0/game", "mixamorig:Head", 0.1789),
        ("cc0/game", "Jaw", 0.0494),
        ("cc0/game", "mixamorig:LeftShoulder", 0.0896),
        ("cc0/game", "mixamorig:LeftArm", 0.0599),
        ("cc0/game", "mixamorig:LeftForeArm", 0.0392),
        ("cc0/game", "mixamorig:LeftHand", 0.0238),
        ("cc0/game", "mixamorig:LeftHandThumb1", 0.0240),
        ("cc0/game", "mixamorig:LeftHandThumb2", 0.0178),
        ("cc0/game", "mixamorig:LeftHandThumb3", 0.0077),
        ("cc0/game", "mixamorig:LeftHandIndex1", 0.0172),
        ("cc0/game", "mixamorig:LeftHandIndex2", 0.0119),
        ("cc0/game", "mixamorig:LeftHandIndex3", 0.0078),
        ("cc0/game", "mixamorig:LeftHandMiddle1", 0.0137),
        ("cc0/game", "mixamorig:LeftHandMiddle2", 0.0110),
        ("cc0/game", "mixamorig:LeftHandMiddle3", 0.0096),
        ("cc0/game", "mixamorig:LeftHandRing1", 0.0169),
        ("cc0/game", "mixamorig:LeftHandRing2", 0.0182),
        ("cc0/game", "mixamorig:LeftHandRing3", 0.0101),
        ("cc0/game", "mixamorig:LeftHandPinky1", 0.0216),
        ("cc0/game", "mixamorig:LeftHandPinky2", 0.0116),
        ("cc0/game", "mixamorig:LeftHandPinky3", 0.0107),
        ("cc0/game", "mixamorig:LeftUpLeg", 0.1114),
        ("cc0/game", "mixamorig:LeftLeg", 0.0557),
        ("cc0/game", "mixamorig:LeftFoot", 0.0392),
        ("cc0/game", "mixamorig:LeftToeBase", 0.0208),
        ("cc0/game", "mixamorig:RightShoulder", 0.0882),
        ("cc0/game", "mixamorig:RightArm", 0.0599),
        ("cc0/game", "mixamorig:RightForeArm", 0.0392),
        ("cc0/game", "mixamorig:RightHand", 0.0238),
        ("cc0/game", "mixamorig:RightHandThumb1", 0.0240),
        ("cc0/game", "mixamorig:RightHandThumb2", 0.0178),
        ("cc0/game", "mixamorig:RightHandThumb3", 0.0077),
        ("cc0/game", "mixamorig:RightHandIndex1", 0.0172),
        ("cc0/game", "mixamorig:RightHandIndex2", 0.0119),
        ("cc0/game", "mixamorig:RightHandIndex3", 0.0078),
        ("cc0/game", "mixamorig:RightHandMiddle1", 0.0137),
        ("cc0/game", "mixamorig:RightHandMiddle2", 0.0110),
        ("cc0/game", "mixamorig:RightHandMiddle3", 0.0096),
        ("cc0/game", "mixamorig:RightHandRing1", 0.0169),
        ("cc0/game", "mixamorig:RightHandRing2", 0.0182),
        ("cc0/game", "mixamorig:RightHandRing3", 0.0101),
        ("cc0/game", "mixamorig:RightHandPinky1", 0.0216),
        ("cc0/game", "mixamorig:RightHandPinky2", 0.0116),
        ("cc0/game", "mixamorig:RightHandPinky3", 0.0107),
        ("cc0/game", "mixamorig:RightUpLeg", 0.1114),
        ("cc0/game", "mixamorig:RightLeg", 0.0557),
        ("cc0/game", "mixamorig:RightFoot", 0.0392),
        ("cc0/game", "mixamorig:RightToeBase", 0.0208),
        ("cc0/full", "mixamorig:Hips", 0.1195),
        ("cc0/full", "mixamorig:Spine", 0.1186),
        ("cc0/full", "mixamorig:Spine1", 0.1287),
        ("cc0/full", "mixamorig:Spine2", 0.1057),
        ("cc0/full", "mixamorig:Neck", 0.1807),
        ("cc0/full", "mixamorig:Head", 0.1536),
        ("cc0/full", "Jaw", 0.0275),
        ("cc0/full", "mixamorig:LeftShoulder", 0.0865),
        ("cc0/full", "mixamorig:LeftArm", 0.0599),
        ("cc0/full", "mixamorig:LeftForeArm", 0.0394),
        ("cc0/full", "mixamorig:LeftHand", 0.0234),
        ("cc0/full", "mixamorig:LeftHandThumb1", 0.0248),
        ("cc0/full", "mixamorig:LeftHandThumb2", 0.0133),
        ("cc0/full", "mixamorig:LeftHandThumb3", 0.0067),
        ("cc0/full", "mixamorig:LeftHandIndex1", 0.0130),
        ("cc0/full", "mixamorig:LeftHandIndex2", 0.0093),
        ("cc0/full", "mixamorig:LeftHandIndex3", 0.0056),
        ("cc0/full", "mixamorig:LeftHandMiddle1", 0.0114),
        ("cc0/full", "mixamorig:LeftHandMiddle2", 0.0077),
        ("cc0/full", "mixamorig:LeftHandMiddle3", 0.0048),
        ("cc0/full", "mixamorig:LeftHandRing1", 0.0139),
        ("cc0/full", "mixamorig:LeftHandRing2", 0.0076),
        ("cc0/full", "mixamorig:LeftHandRing3", 0.0045),
        ("cc0/full", "mixamorig:LeftHandPinky1", 0.0148),
        ("cc0/full", "mixamorig:LeftHandPinky2", 0.0076),
        ("cc0/full", "mixamorig:LeftHandPinky3", 0.0067),
        ("cc0/full", "mixamorig:LeftUpLeg", 0.1114),
        ("cc0/full", "mixamorig:LeftLeg", 0.0559),
        ("cc0/full", "mixamorig:LeftFoot", 0.0413),
        ("cc0/full", "mixamorig:LeftToeBase", 0.0140),
        ("cc0/full", "mixamorig:RightShoulder", 0.0898),
        ("cc0/full", "mixamorig:RightArm", 0.0599),
        ("cc0/full", "mixamorig:RightForeArm", 0.0394),
        ("cc0/full", "mixamorig:RightHand", 0.0234),
        ("cc0/full", "mixamorig:RightHandThumb1", 0.0248),
        ("cc0/full", "mixamorig:RightHandThumb2", 0.0133),
        ("cc0/full", "mixamorig:RightHandThumb3", 0.0067),
        ("cc0/full", "mixamorig:RightHandIndex1", 0.0130),
        ("cc0/full", "mixamorig:RightHandIndex2", 0.0093),
        ("cc0/full", "mixamorig:RightHandIndex3", 0.0056),
        ("cc0/full", "mixamorig:RightHandMiddle1", 0.0114),
        ("cc0/full", "mixamorig:RightHandMiddle2", 0.0077),
        ("cc0/full", "mixamorig:RightHandMiddle3", 0.0048),
        ("cc0/full", "mixamorig:RightHandRing1", 0.0139),
        ("cc0/full", "mixamorig:RightHandRing2", 0.0076),
        ("cc0/full", "mixamorig:RightHandRing3", 0.0045),
        ("cc0/full", "mixamorig:RightHandPinky1", 0.0148),
        ("cc0/full", "mixamorig:RightHandPinky2", 0.0076),
        ("cc0/full", "mixamorig:RightHandPinky3", 0.0067),
        ("cc0/full", "mixamorig:RightUpLeg", 0.1114),
        ("cc0/full", "mixamorig:RightLeg", 0.0559),
        ("cc0/full", "mixamorig:RightFoot", 0.0413),
        ("cc0/full", "mixamorig:RightToeBase", 0.0140),
    ];

    /// Joints allowed past Blender's reach plus 1 cm, with their own ceiling
    /// (m): the finger pass's hat blends reach half a phalanx past each
    /// knuckle (+1.1 to 1.8 cm), and `Spine2`'s chest region reaches
    /// 6-7 cm further than Blender's at p95 (measured 0.178 game, 0.168
    /// full in bx_8sskxh2u; its longest reach stays below Blender's). Open:
    /// design §21.
    fn reach_allowance(joint: &str) -> Option<f32> {
        if joint.ends_with("Spine2") {
            return Some(0.19);
        }
        let finger = ["Thumb", "Index", "Middle", "Ring", "Pinky"]
            .iter()
            .any(|f| joint.contains(f));
        finger.then_some(0.045)
    }

    /// Every joint's p95 reach on the CC0 bodies stays within Blender's
    /// plus 1 cm (or its stored allowance), and the longest is at most
    /// Blender's longest plus 1 cm.
    #[test]
    fn cc0_reach_within_blender() {
        for c in reach_cases().iter().filter(|c| c.name.starts_with("cc0/")) {
            let ours = reach(c, &reach_ours(c, &AutoWeightsOptions::default()));
            let mut longest = (0f32, 0f32);
            for (j, _, _, p95, _) in ours {
                let name = c.skel.bones[j as usize].name.as_str();
                let Some(&(_, _, b)) = BLENDER_REACH_P95
                    .iter()
                    .find(|e| e.0 == c.name && e.1 == name)
                else {
                    continue;
                };
                longest = (longest.0.max(p95), longest.1.max(b));
                let limit = reach_allowance(name).unwrap_or(b + 0.01);
                assert!(
                    p95 <= limit.max(b + 0.01),
                    "{} {name}: reach p95 {p95:.4} m, Blender {b:.4} m, limit {limit:.4}",
                    c.name
                );
            }
            assert!(
                longest.0 <= longest.1 + 0.01,
                "{}: longest reach {:.4} m, Blender {:.4} m",
                c.name,
                longest.0,
                longest.1
            );
        }
    }

    /// A rigid motion `x -> r x + t`.
    #[derive(Clone, Copy)]
    struct Rigid {
        r: [[f32; 3]; 3],
        t: Point3,
    }

    impl Rigid {
        const ID: Rigid = Rigid {
            r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            t: [0.0; 3],
        };
        fn apply(&self, p: Point3) -> Point3 {
            let m = &self.r;
            [
                m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + self.t[0],
                m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + self.t[1],
                m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + self.t[2],
            ]
        }
        /// Rotation by `deg` about the unit `axis` through `c`.
        fn about(axis: Point3, deg: f32, c: Point3) -> Rigid {
            let (s, co) = deg.to_radians().sin_cos();
            let [x, y, z] = axis;
            let k = 1.0 - co;
            let r = [
                [co + x * x * k, x * y * k - z * s, x * z * k + y * s],
                [y * x * k + z * s, co + y * y * k, y * z * k - x * s],
                [z * x * k - y * s, z * y * k + x * s, co + z * z * k],
            ];
            let rc = Rigid { r, t: [0.0; 3] }.apply(c);
            Rigid {
                r,
                t: sub(c, rc),
            }
        }
        /// `self ∘ o`.
        fn then_inner(&self, o: &Rigid) -> Rigid {
            let mut r = [[0f32; 3]; 3];
            for i in 0..3 {
                for j in 0..3 {
                    r[i][j] = (0..3).map(|k| self.r[i][k] * o.r[k][j]).sum();
                }
            }
            Rigid {
                r,
                t: add(
                    Rigid {
                        r: self.r,
                        t: [0.0; 3],
                    }
                    .apply(o.t),
                    self.t,
                ),
            }
        }
    }

    /// World motions of every joint from local rotations given in rest
    /// world space (joint -> (axis, degrees) about the joint's head).
    fn pose(skel: &Skeleton, pos: &[Point3], local: &[(usize, Point3, f32)]) -> Vec<Rigid> {
        let mut m = vec![Rigid::ID; skel.len()];
        for j in 0..skel.len() {
            let parent = skel.bones[j].parent.map_or(Rigid::ID, |p| m[p as usize]);
            m[j] = match local.iter().find(|l| l.0 == j) {
                Some(&(_, axis, deg)) => parent.then_inner(&Rigid::about(axis, deg, pos[j])),
                None => parent,
            };
        }
        m
    }

    fn unit(a: Point3) -> Point3 {
        scale(a, 1.0 / length(a).max(1e-12))
    }

    /// Volume change (%) of the surface patch within `radius` of `c`, as
    /// the cone from `c` (rest vs posed by linear blend skinning).
    fn patch_volume_change(
        c: &ReachCase,
        rows: &[Vec<(u16, f32)>],
        m: &[Rigid],
        centre: Point3,
        radius: f32,
    ) -> f32 {
        let posed: Vec<Point3> = c
            .pos
            .iter()
            .zip(rows)
            .map(|(&p, r)| {
                let (mut q, mut t) = ([0f32; 3], 0f32);
                for &(j, w) in r {
                    q = add(q, scale(m[j as usize].apply(p), w));
                    t += w;
                }
                if t > 0.0 {
                    scale(q, 1.0 / t)
                } else {
                    p
                }
            })
            .collect();
        let vol = |ps: &[Point3]| -> f64 {
            c.tris
                .iter()
                .filter(|t| t.iter().all(|&v| length(sub(c.pos[v as usize], centre)) < radius))
                .map(|t| {
                    let [a, b, d] = t.map(|v| sub(ps[v as usize], centre));
                    dot(a, cross(b, d)) as f64 / 6.0
                })
                .sum()
        };
        let (v0, v1) = (vol(&c.pos), vol(&posed));
        (100.0 * (v1 - v0) / v0.abs().max(1e-12)) as f32
    }

    /// Knee and elbow bends and a wrist twist at 90 and 150 degrees: the
    /// volume change of the patch around the joint (negative = loss; a
    /// candy-wrapper twist collapses the wrist).
    fn print_bends(label: &str, c: &ReachCase, rows: &[Vec<(u16, f32)>]) {
        let s = &c.skel;
        let rig = Rig::new(s, &default_roles(s));
        let find = |names: &[&str]| {
            names
                .iter()
                .find_map(|n| s.bones.iter().position(|b| b.name == *n))
        };
        let front = [0.0, 0.0, 1.0];
        let mut line = Vec::new();
        let knee = find(&["mixamorig:LeftLeg", "L_shin"]);
        let foot = find(&["mixamorig:LeftFoot", "L_foot"]);
        let elbow = find(&["mixamorig:LeftForeArm", "L_forearm"]);
        let hand = find(&["mixamorig:LeftHand", "L_hand"]);
        let twist = find(&["mixamorig:LeftForeArmTwist"]);
        let has = |j: usize| rows.iter().any(|r| r.iter().any(|x| x.0 as usize == j));
        for deg in [90.0f32, 150.0] {
            if let (Some(k), Some(f)) = (knee, foot) {
                if has(k) {
                    let d = unit(sub(rig.pos[f], rig.pos[k]));
                    // The shin swings back.
                    let axis = unit(cross(d, scale(front, -1.0)));
                    let m = pose(s, &rig.pos, &[(k, axis, deg)]);
                    let v = patch_volume_change(c, rows, &m, rig.pos[k], 0.12);
                    line.push(format!("knee{deg} {v:+.1}%"));
                }
            }
            if let (Some(e), Some(h)) = (elbow, hand) {
                if has(e) {
                    let d = unit(sub(rig.pos[h], rig.pos[e]));
                    let axis = unit(cross(d, front));
                    let m = pose(s, &rig.pos, &[(e, axis, deg)]);
                    let v = patch_volume_change(c, rows, &m, rig.pos[e], 0.09);
                    line.push(format!("elbow{deg} {v:+.1}%"));
                    // The wrist twisted about the forearm axis; a twist
                    // joint, if any, takes half.
                    let mut l = vec![(h, d, deg)];
                    if let Some(t) = twist {
                        l = vec![(t, d, deg / 2.0), (h, d, deg / 2.0)];
                    }
                    let m = pose(s, &rig.pos, &l);
                    let v = patch_volume_change(c, rows, &m, rig.pos[h], 0.07);
                    line.push(format!("twist{deg} {v:+.1}%"));
                }
            }
        }
        // Finger-dominated vertices that also take another finger's weight.
        let chain = |j: u16| -> Option<String> {
            let n = &s.bones[j as usize].name;
            let f = ["Thumb", "Index", "Middle", "Ring", "Pinky"]
                .iter()
                .find(|f| n.contains(*f))?;
            let side = if n.contains("Left") { "L" } else { "R" };
            Some(format!("{side}{f}"))
        };
        let mut cross = 0;
        let mut any_finger = false;
        for r in rows {
            let Some(top) = r.iter().max_by(|a, b| a.1.total_cmp(&b.1)) else {
                continue;
            };
            let Some(ct) = chain(top.0) else { continue };
            any_finger = true;
            if r.iter()
                .filter(|x| x.1 > 0.01)
                .any(|x| chain(x.0).is_some_and(|c2| c2 != ct))
            {
                cross += 1;
            }
        }
        if any_finger {
            line.push(format!("xfinger {cross}"));
        }
        if !line.is_empty() {
            eprintln!("BEND {label} {} {}", c.name, line.join(" "));
        }
    }

    /// How far each joint's weight reaches along the surface, ours and (with
    /// `MF_REACH_BLENDER`) Blender's on the same welded meshes and bones;
    /// `MF_REACH_DUMP` writes the meshes and bones for
    /// bench-blender/heat_dump.py. A report, run with `--ignored`.
    #[test]
    #[ignore]
    fn weights_reach_report() {
        let cases = reach_cases();
        let blender: Option<serde_json::Value> = std::env::var("MF_REACH_BLENDER")
            .ok()
            .map(|p| serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap());
        let mut dump = Vec::new();
        for c in &cases {
            let d = AutoWeightsOptions::default;
            let mut variants = vec![
                ("default".to_string(), d()),
                ("hlab".to_string(), AutoWeightsOptions::hlab()),
            ];
            if std::env::var_os("MF_REACH_VARIANTS").is_some() {
                for (s0, s1) in [(0.25, 1.0), (0.5, 1.0), (0.5, 1.5), (1.0, 2.0), (0.0, 1.0)] {
                    variants.push((
                        format!("cap={s0}-{s1}"),
                        AutoWeightsOptions {
                            locality: Some(crate::weights::api::Locality {
                                start: s0,
                                end: s1,
                                visibility: true,
                            }),
                            ..d()
                        },
                    ));
                }
                variants.push((
                    "default+fingers".to_string(),
                    AutoWeightsOptions {
                        finger_blend: 0.5,
                        ..d()
                    },
                ));
                variants.push((
                    "no-visibility".to_string(),
                    AutoWeightsOptions {
                        locality: Some(crate::weights::api::Locality {
                            visibility: false,
                            ..Default::default()
                        }),
                        ..d()
                    },
                ));
                variants.push((
                    "visibility-only".to_string(),
                    AutoWeightsOptions {
                        locality: Some(crate::weights::api::Locality {
                            start: 1e3,
                            end: 2e3,
                            visibility: true,
                        }),
                        ..d()
                    },
                ));
            }
            for (label, o) in &variants {
                let rows = reach_ours(c, o);
                print_reach(label, c, &reach(c, &rows));
                print_bends(label, c, &rows);
            }
            if let Some(b) = &blender {
                let names: std::collections::HashMap<&str, u16> = c
                    .skel
                    .bones
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (b.name.as_str(), i as u16))
                    .collect();
                let rows: Vec<Vec<(u16, f32)>> = b[&c.name]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| {
                        let r = r.as_object().unwrap();
                        let t: f64 = r.values().map(|x| x.as_f64().unwrap()).sum();
                        r.iter()
                            .map(|(k, x)| {
                                (
                                    names[k.as_str()],
                                    (x.as_f64().unwrap() / t.max(1e-12)) as f32,
                                )
                            })
                            .collect()
                    })
                    .collect();
                assert_eq!(rows.len(), c.pos.len());
                print_reach("blender", c, &reach(c, &rows));
                print_bends("blender", c, &rows);
            }
            let rig = Rig::new(&c.skel, &default_roles(&c.skel));
            let deform: Vec<u16> = rig.bones.iter().map(|b| b.joint).collect();
            let bones: Vec<serde_json::Value> = rig
                .bones
                .iter()
                .map(|b| {
                    // Parent: the nearest deforming ancestor.
                    let mut p = c.skel.bones[b.joint as usize].parent;
                    while let Some(q) = p {
                        if deform.contains(&q) {
                            break;
                        }
                        p = c.skel.bones[q as usize].parent;
                    }
                    serde_json::json!({
                        "name": c.skel.bones[b.joint as usize].name,
                        "parent": p.map(|q| c.skel.bones[q as usize].name.clone()),
                        "head": b.a, "tail": b.b,
                    })
                })
                .collect();
            dump.push(serde_json::json!({"name": c.name, "positions": c.pos,
            "tris": c.tris, "bones": bones}));
        }
        if let Ok(p) = std::env::var("MF_REACH_DUMP") {
            std::fs::write(&p, serde_json::Value::Array(dump).to_string()).unwrap();
            eprintln!("wrote {p}");
        }
    }
}
