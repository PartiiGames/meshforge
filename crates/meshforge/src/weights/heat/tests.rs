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
        .filter(|&v| attach_vertex(p[v], p[v], &rig, Some(&bvh), 6, 1.0, 1e-5, &[]).h == 0.0)
        .count();
    assert!((un as f32) < 0.08 * p.len() as f32, "{un} of {}", p.len());
}
