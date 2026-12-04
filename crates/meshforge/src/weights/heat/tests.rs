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
