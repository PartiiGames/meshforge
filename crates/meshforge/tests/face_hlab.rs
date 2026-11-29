//! Mouth refinement on an hlab head (all rights reserved: read from
//! `testdata/hlab/`, which is git-ignored; skipped when absent; nothing is
//! written to disk).

use meshforge::face::{
    detect_mouth, refine_mouth, retarget_morphs, MorphTransfer, MouthHint, MouthOptions,
    RefineOptions,
};
use meshforge::io::gltf::{read_primitive, write_primitive, RawPrimitive, RawTargetChannel};

fn path() -> String {
    format!(
        "{}/../../testdata/hlab/hero-man/game.glb",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn target_names(bytes: &[u8]) -> Vec<String> {
    let n = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let doc: serde_json::Value = serde_json::from_slice(&bytes[20..20 + n]).unwrap();
    doc.pointer("/meshes/0/extras/targetNames")
        .and_then(|a| a.as_array())
        .map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

#[test]
fn hlab_game_head_refines_and_round_trips() {
    let Ok(bytes) = std::fs::read(path()) else {
        eprintln!("skipped: {} not present", path());
        return;
    };
    let raw = read_primitive(&bytes, 0, 0).unwrap();
    let names = target_names(&bytes);
    let n = raw.vertex_count();
    let pos: Vec<[f32; 3]> = raw
        .attribute("POSITION")
        .unwrap()
        .chunks_exact(3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();
    let tris: Vec<[u32; 3]> = raw.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    // Hint: around the vertices the smile shapes move most.
    let k = names.iter().position(|x| x == "mouthSmileLeft").unwrap();
    let d = raw.targets[k].iter().find(|c| c.name == "POSITION").unwrap();
    let mut mv: Vec<(f32, u32)> = d
        .deltas
        .indices
        .iter()
        .zip(&d.deltas.values)
        .map(|(&i, v)| (-(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]), i))
        .collect();
    mv.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let top = &mv[..mv.len().min(20)];
    let mut c = [0f32; 3];
    for &(_, i) in top {
        for d in 0..3 {
            c[d] += pos[i as usize][d] / top.len() as f32;
        }
    }
    // The left corner region: the mouth centre is within a few cm.
    let hint = MouthHint {
        center: c,
        radius: 0.04,
        up: [0.0, 1.0, 0.0],
        forward: [0.0, 0.0, 1.0],
    };
    let opts = MouthOptions::default();
    let Ok(m) = detect_mouth(&pos, &tris, &hint, &opts) else {
        eprintln!("skipped: no lip contact on this tier");
        return;
    };
    let (r, _, _) = refine_mouth(&pos, &tris, &m, &opts, 150, &RefineOptions::default()).unwrap();
    assert!(r.added_triangles() <= 150);
    let pm = &r.parent_map;
    // Rebuild the primitive: positions, linear for the rest; Frames morphs.
    let mut attributes = Vec::new();
    for (name, nc, vals) in &raw.attributes {
        let mut v = vals.clone();
        if name == "POSITION" {
            for p in &r.positions[n..] {
                v.extend_from_slice(p);
            }
        } else {
            for row in 0..pm.num_new() {
                let (ix, w) = pm.linear.row(row);
                let mut acc = vec![0f64; *nc];
                for (&j, &c) in ix.iter().zip(w) {
                    for q in 0..*nc {
                        acc[q] += c * vals[j as usize * nc + q] as f64;
                    }
                }
                v.extend(acc.iter().map(|&x| x as f32));
            }
        }
        attributes.push((name.clone(), *nc, v));
    }
    let targets: Vec<Vec<RawTargetChannel>> = raw
        .targets
        .iter()
        .map(|t| {
            t.iter()
                .map(|ch| RawTargetChannel {
                    name: ch.name.clone(),
                    deltas: retarget_morphs(
                        &pos,
                        &tris,
                        &r,
                        std::slice::from_ref(&ch.deltas),
                        MorphTransfer::Frames,
                    )
                    .pop()
                    .unwrap(),
                })
                .collect()
        })
        .collect();
    let new = RawPrimitive {
        attributes,
        indices: r.triangles.iter().flatten().copied().collect(),
        targets,
    };
    let glb = write_primitive(&bytes, 0, 0, &new).unwrap();
    let back = read_primitive(&glb, 0, 0).unwrap();
    assert_eq!(back.vertex_count(), n + pm.num_new());
    assert_eq!(back.targets.len(), raw.targets.len());
    for (name, nc, vals) in &raw.attributes {
        assert_eq!(&back.attribute(name).unwrap()[..n * nc], &vals[..], "{name}");
    }
    for (a, b) in raw.targets.iter().zip(&back.targets) {
        for (ca, cb) in a.iter().zip(b) {
            assert_eq!(ca.deltas.to_dense(n), cb.deltas.to_dense(n)[..n].to_vec());
        }
    }
    // The rest of the file still imports.
    meshforge::io::gltf::import(&glb).unwrap();
}
