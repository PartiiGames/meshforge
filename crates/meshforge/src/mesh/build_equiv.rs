//! Equivalence tests for the builder: a frozen copy of the builder as of
//! 9204e21 (before the perf-newops changes) must give the same mesh and
//! report, field for field, as the current one on random and degenerate
//! soups; the tiled build must equal the plain build.
#![allow(clippy::needless_range_loop)]

use super::super::{HalfEdge, Mesh, DEAD, NONE};
use super::{build, BuildError, BuildReport};
use crate::math::Point3;
use proptest::prelude::*;

// ---------------------------------------------------------------------------
// Frozen reference: the builder at 9204e21, unchanged apart from its name.
// ---------------------------------------------------------------------------

/// `groups`: optional group id per input face. An edge used by more than two
/// faces is normally cut; with groups, its uses are paired within each group
/// that has exactly one use in each direction (e.g. two solids touching along
/// an edge stay two closed sheets). Only used by `ops::boolean`.
fn old_build(
    positions: &[Point3],
    corners: &[u32],
    offsets: &[u32],
    want_report: bool,
    groups: Option<&[u32]>,
) -> Result<(Mesh, Option<BuildReport>), BuildError> {
    let np = positions.len();
    if np >= (DEAD / 4) as usize || corners.len() >= (DEAD / 4) as usize {
        return Err(BuildError::TooLarge);
    }
    let nf_in = offsets.len().saturating_sub(1);
    if offsets.first().is_some_and(|&o| o != 0)
        || offsets.last().is_some_and(|&o| o as usize != corners.len())
        || offsets.windows(2).any(|w| w[0] > w[1])
    {
        return Err(BuildError::BadIndexCount(corners.len()));
    }
    for (i, p) in positions.iter().enumerate() {
        if !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()) {
            return Err(BuildError::NonFinitePosition { vertex: i });
        }
    }
    for f in 0..nf_in {
        for &c in &corners[offsets[f] as usize..offsets[f + 1] as usize] {
            if c as usize >= np {
                return Err(BuildError::IndexOutOfRange { face: f, index: c });
            }
        }
    }

    // --- 1+2: clean faces ------------------------------------------------
    let mut pos = positions.to_vec();
    let mut vorig: Vec<u32> = if want_report {
        (0..np as u32).collect()
    } else {
        Vec::new()
    };
    let mut fv: Vec<u32> = Vec::with_capacity(corners.len());
    let mut foff: Vec<u32> = Vec::with_capacity(nf_in + 1);
    foff.push(0);
    let mut forig: Vec<u32> = Vec::new();
    let mut corig: Vec<u32> = Vec::new();
    let mut dropped: Vec<u32> = Vec::new();
    let mut stamp: Vec<u32> = vec![u32::MAX; np];
    let mut split_vertices = 0usize;
    for f in 0..nf_in {
        let (a, b) = (offsets[f] as usize, offsets[f + 1] as usize);
        let start = fv.len();
        for (k, &v) in corners[a..b].iter().enumerate() {
            if fv.len() > start && fv[fv.len() - 1] == v {
                continue;
            }
            fv.push(v);
            if want_report {
                corig.push((a + k) as u32);
            }
        }
        while fv.len() > start + 1 && fv[fv.len() - 1] == fv[start] {
            fv.pop();
            if want_report {
                corig.pop();
            }
        }
        if fv.len() - start < 3 {
            fv.truncate(start);
            if want_report {
                corig.truncate(start);
            }
            dropped.push(f as u32);
            continue;
        }
        for i in start..fv.len() {
            let v = fv[i] as usize;
            if stamp[v] == f as u32 {
                let nv = pos.len() as u32;
                pos.push(pos[v]);
                if want_report {
                    vorig.push(vorig[v]);
                }
                stamp.push(f as u32);
                fv[i] = nv;
                split_vertices += 1;
            } else {
                stamp[v] = f as u32;
            }
        }
        foff.push(fv.len() as u32);
        if want_report {
            forig.push(f as u32);
        }
    }
    drop(stamp);
    let nc = fv.len();
    let nf = foff.len() - 1;
    let nv0 = pos.len();

    // Target vertex of each corner's directed edge.
    let mut cto: Vec<u32> = vec![0; nc];
    for f in 0..nf {
        let (s, e) = (foff[f] as usize, foff[f + 1] as usize);
        cto[s..e - 1].copy_from_slice(&fv[s + 1..e]);
        cto[e - 1] = fv[s];
    }

    // --- 3: edge pairing (bucket by min endpoint, sort bucket by max) ----
    let mut cnt: Vec<u32> = vec![0; nv0 + 1];
    for c in 0..nc {
        cnt[fv[c].min(cto[c]) as usize + 1] += 1;
    }
    for i in 0..nv0 {
        cnt[i + 1] += cnt[i];
    }
    let mut bucket: Vec<u32> = vec![0; nc];
    {
        let mut fill = cnt.clone();
        for c in 0..nc {
            let k = fv[c].min(cto[c]) as usize;
            bucket[fill[k] as usize] = c as u32;
            fill[k] += 1;
        }
    }
    let mut partner: Vec<u32> = vec![NONE; nc];
    let mut nonmanifold_edges = 0usize;
    for lo in 0..nv0 {
        let bk = &mut bucket[cnt[lo] as usize..cnt[lo + 1] as usize];
        if bk.len() < 2 {
            continue;
        }
        let hi = |c: u32| fv[c as usize].max(cto[c as usize]);
        bk.sort_unstable_by_key(|&c| hi(c));
        let mut i = 0;
        while i < bk.len() {
            let h = hi(bk[i]);
            let mut j = i + 1;
            while j < bk.len() && hi(bk[j]) == h {
                j += 1;
            }
            if j - i == 2 {
                let (c0, c1) = (bk[i] as usize, bk[i + 1] as usize);
                if fv[c0] != fv[c1] {
                    partner[c0] = c1 as u32;
                    partner[c1] = c0 as u32;
                } else {
                    nonmanifold_edges += 1;
                }
            } else if j - i > 2 {
                let paired = groups
                    .is_some_and(|g| pair_by_group(&bk[i..j], g, &forig, &foff, &fv, &mut partner));
                if !paired {
                    nonmanifold_edges += 1;
                }
            }
            i = j;
        }
    }
    drop(bucket);
    drop(cnt);

    // Assign edges in corner order: each paired corner couple shares one
    // edge; each unpaired corner gets an edge with a boundary twin.
    let mut c2h: Vec<u32> = vec![NONE; nc];
    let mut ne: u32 = 0;
    for c in 0..nc {
        if c2h[c] == NONE {
            c2h[c] = 2 * ne;
            if partner[c] != NONE {
                c2h[partner[c] as usize] = 2 * ne + 1;
            }
            ne += 1;
        }
    }
    let nh = 2 * ne as usize;
    let blank = HalfEdge {
        from: NONE,
        next: NONE,
        prev: NONE,
        face: NONE,
    };
    let mut he: Vec<HalfEdge> = vec![blank; nh];
    for f in 0..nf {
        let (s, e) = (foff[f] as usize, foff[f + 1] as usize);
        for c in s..e {
            let cn = if c + 1 == e { s } else { c + 1 };
            let cp = if c == s { e - 1 } else { c - 1 };
            he[c2h[c] as usize] = HalfEdge {
                from: fv[c],
                next: c2h[cn],
                prev: c2h[cp],
                face: f as u32,
            };
        }
    }
    for c in 0..nc {
        if partner[c] == NONE {
            let b = (c2h[c] ^ 1) as usize;
            he[b].from = cto[c];
        }
    }
    drop(partner);
    drop(cto);

    // --- 4: vertex fans ----------------------------------------------------
    let mut vcnt: Vec<u32> = vec![0; nv0 + 1];
    for &v in &fv {
        vcnt[v as usize + 1] += 1;
    }
    for i in 0..nv0 {
        vcnt[i + 1] += vcnt[i];
    }
    let mut vout: Vec<u32> = vec![0; nc];
    {
        let mut fill = vcnt.clone();
        for c in 0..nc {
            let v = fv[c] as usize;
            vout[fill[v] as usize] = c2h[c];
            fill[v] += 1;
        }
    }
    let mut v_he: Vec<u32> = vec![NONE; nv0];
    let mut visited: Vec<bool> = vec![false; nh];
    for v in 0..nv0 {
        let mut first_fan = true;
        for &h0 in &vout[vcnt[v] as usize..vcnt[v + 1] as usize] {
            if visited[h0 as usize] {
                continue;
            }
            // Walk backwards (h -> next(twin(h))) to the start of an open fan.
            let mut h = h0;
            let mut closed = false;
            loop {
                let t = (h ^ 1) as usize;
                if he[t].face == NONE {
                    break;
                }
                let n = he[t].next;
                if n == h0 {
                    closed = true;
                    break;
                }
                h = n;
            }
            let start = if closed { h0 } else { h };
            let vid = if first_fan {
                v as u32
            } else {
                let nv = pos.len() as u32;
                pos.push(pos[v]);
                if want_report {
                    vorig.push(vorig[v]);
                }
                v_he.push(NONE);
                split_vertices += 1;
                nv
            };
            first_fan = false;
            // Walk forwards (h -> twin(prev(h))) over the whole fan.
            let mut h = start;
            let last = loop {
                visited[h as usize] = true;
                he[h as usize].from = vid;
                let t = he[h as usize].prev ^ 1;
                if he[t as usize].face == NONE || t == start {
                    break h;
                }
                h = t;
            };
            if closed {
                v_he[vid as usize] = start;
            } else {
                let bo = he[last as usize].prev ^ 1;
                let bi = start ^ 1;
                he[bo as usize].from = vid;
                he[bi as usize].next = bo;
                he[bo as usize].prev = bi;
                v_he[vid as usize] = bo;
            }
        }
    }
    drop(visited);
    drop(vout);

    let f_he: Vec<u32> = (0..nf).map(|f| c2h[foff[f] as usize]).collect();
    let report = if want_report {
        let mut corner_origin = vec![NONE; nh];
        for c in 0..nc {
            corner_origin[c2h[c] as usize] = corig[c];
        }
        Some(BuildReport {
            vertex_origin: vorig,
            face_origin: forig,
            corner_origin,
            dropped_faces: dropped,
            split_vertices,
            nonmanifold_edges,
        })
    } else {
        None
    };
    let mesh = Mesh {
        v_he: v_he.into(),
        pos,
        he: he.into(),
        f_he: f_he.into(),
        ..Mesh::default()
    };
    Ok((mesh, report))
}

/// Pairs the uses `run` of one undirected edge within face groups: a group
/// with exactly one use in each direction becomes one manifold edge. Returns
/// true if every use was paired.
fn pair_by_group(
    run: &[u32],
    groups: &[u32],
    forig: &[u32],
    foff: &[u32],
    fv: &[u32],
    partner: &mut [u32],
) -> bool {
    let group = |c: u32| {
        // Face of corner c (cleaned numbering), then its input face's group.
        let f = foff.partition_point(|&o| o <= c) - 1;
        let fin = forig.get(f).map_or(f, |&x| x as usize);
        groups.get(fin).copied().unwrap_or(u32::MAX)
    };
    let mut all = true;
    for (k, &c) in run.iter().enumerate() {
        if partner[c as usize] != NONE {
            continue;
        }
        let g = group(c);
        let same: Vec<u32> = run[k..]
            .iter()
            .copied()
            .filter(|&x| group(x) == g)
            .collect();
        if same.len() == 2 && fv[same[0] as usize] != fv[same[1] as usize] {
            partner[same[0] as usize] = same[1];
            partner[same[1] as usize] = same[0];
        } else {
            all = false;
        }
    }
    all
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

type Built = Result<(Mesh, Option<BuildReport>), BuildError>;

fn same(a: &Built, b: &Built) {
    // Mesh and report derive PartialEq over every array; the Debug dump
    // also pins float bits (-0.0, NaN never occur: positions are checked).
    assert_eq!(a, b);
    assert_eq!(format!("{a:?}"), format!("{b:?}"));
}

fn flat(faces: &[Vec<u32>]) -> (Vec<u32>, Vec<u32>) {
    let mut c = Vec::new();
    let mut o = vec![0];
    for f in faces {
        c.extend_from_slice(f);
        o.push(c.len() as u32);
    }
    (c, o)
}

fn check(pos: &[Point3], faces: &[Vec<u32>], groups: Option<&[u32]>) {
    let (c, o) = flat(faces);
    for report in [false, true] {
        let new = build(pos, &c, &o, report, groups);
        let old = old_build(pos, &c, &o, report, groups);
        same(&new, &old);
    }
}

/// A soup with every repair: consecutive repeats, a repeat inside a face,
/// an edge used by three faces, a flipped neighbour, a bowtie vertex, a
/// degenerate face, a face of more than 8 corners and an isolated vertex.
fn degenerate_soup() -> (Vec<Point3>, Vec<Vec<u32>>) {
    let pos: Vec<Point3> = (0..16)
        .map(|i| [(i % 4) as f32, (i / 4) as f32, (i % 3) as f32 * 0.1])
        .collect();
    let faces = vec![
        vec![0, 1, 5, 4],
        vec![1, 1, 2, 6, 5],
        vec![0, 4, 0, 8],
        vec![1, 5, 9],
        vec![5, 1, 10],
        vec![1, 5, 11],
        vec![2, 3, 7],
        vec![2, 7, 3],
        vec![6, 7, 11],
        vec![6, 14, 13],
        vec![12, 12, 13],
        vec![12, 13],
        vec![0, 1, 2, 3, 7, 11, 15, 14, 13, 12, 8, 4],
        vec![4, 8, 9, 5, 9, 10, 6],
    ];
    (pos, faces)
}

#[test]
fn degenerate_and_empty_soups_match_the_frozen_builder() {
    let (pos, faces) = degenerate_soup();
    check(&pos, &faces, None);
    check(&pos, &[], None);
    check(&[], &[], None);
    check(&pos, &[vec![0, 0, 0], vec![1, 2]], None);
    // Groups (boolean path): three faces on one edge, two in group 0.
    check(
        &pos,
        &faces,
        Some(&[0, 1, 0, 0, 0, 1, 2, 2, 0, 0, 1, 1, 0, 1]),
    );
    // Errors: out-of-range index, non-finite position, bad offsets.
    check(&pos, &[vec![0, 1, 99]], None);
    let mut nan = pos.clone();
    nan[3][1] = f32::INFINITY;
    check(&nan, &faces, None);
    same(
        &build(&pos, &[0, 1, 2], &[0, 2], false, None),
        &old_build(&pos, &[0, 1, 2], &[0, 2], false, None),
    );
}

fn soup() -> impl Strategy<Value = (Vec<Point3>, Vec<Vec<u32>>, Vec<u32>)> {
    (3usize..40).prop_flat_map(|nv| {
        (
            prop::collection::vec([-1.0f32..1.0, -1.0f32..1.0, -1.0f32..1.0], nv),
            prop::collection::vec(prop::collection::vec(0..nv as u32, 1..12), 0..60),
            prop::collection::vec(0u32..3, 60),
        )
    })
}

/// A closed-ish grid of quads (manifold, open border) with a few faces
/// flipped or duplicated, so pairing and fans see realistic valences.
fn grid_soup() -> impl Strategy<Value = (Vec<Point3>, Vec<Vec<u32>>)> {
    (2u32..9, 2u32..9, prop::collection::vec(0u8..12, 64)).prop_map(|(w, h, edits)| {
        let pos: Vec<Point3> = (0..(w + 1) * (h + 1))
            .map(|i| [(i % (w + 1)) as f32, (i / (w + 1)) as f32, 0.0])
            .collect();
        let mut faces = Vec::new();
        for j in 0..h {
            for i in 0..w {
                let v = |a: u32, b: u32| (j + b) * (w + 1) + i + a;
                let f = vec![v(0, 0), v(1, 0), v(1, 1), v(0, 1)];
                match edits[(faces.len()) % 64] {
                    0 => faces.push(f.into_iter().rev().collect()),
                    1 => {
                        faces.push(f.clone());
                        faces.push(f);
                    }
                    2 => {}
                    3 => {
                        faces.push(vec![f[0], f[1], f[2]]);
                        faces.push(vec![f[0], f[2], f[3]]);
                    }
                    _ => faces.push(f),
                }
            }
        }
        (pos, faces)
    })
}

/// A closed triangulated torus (every vertex interior, the builder's
/// all-triangle fast path) with a few triangles flipped, dropped,
/// duplicated, made degenerate or shuffled.
fn torus_soup() -> impl Strategy<Value = (Vec<Point3>, Vec<Vec<u32>>)> {
    (
        3u32..9,
        3u32..9,
        prop::collection::vec(0u8..40, 128),
        0u8..4,
    )
        .prop_map(|(w, h, edits, mode)| {
            let pos: Vec<Point3> = (0..w * h)
                .map(|i| [(i % w) as f32, (i / w) as f32, (i % 3) as f32])
                .collect();
            let mut faces: Vec<Vec<u32>> = Vec::new();
            for j in 0..h {
                for i in 0..w {
                    let v = |a: u32, b: u32| ((j + b) % h) * w + (i + a) % w;
                    for f in [
                        vec![v(0, 0), v(1, 0), v(1, 1)],
                        vec![v(0, 0), v(1, 1), v(0, 1)],
                    ] {
                        // mode 0: no edits; 1: only rotations (still clean).
                        let e = match (mode, edits[faces.len() % 128]) {
                            (0, _) => 99,
                            (1, e) if e != 4 => 99,
                            (_, e) => e,
                        };
                        match e {
                            0 => faces.push(f.into_iter().rev().collect()),
                            1 => {}
                            2 => {
                                faces.push(f.clone());
                                faces.push(f);
                            }
                            3 => faces.push(vec![f[0], f[0], f[1]]),
                            4 => faces.push(vec![f[1], f[2], f[0]]),
                            _ => faces.push(f),
                        }
                    }
                }
            }
            (pos, faces)
        })
}

/// Soups the cleaning pass leaves unchanged (every face 3 to 12 distinct
/// corners, or all triangles), so the builder's clean fast path runs, but
/// far from manifold: few vertices shared by many faces give edges used 3+
/// times and bow-tie vertices, and some faces repeat in the same direction.
fn clean_nonmanifold_soup() -> impl Strategy<Value = (Vec<Point3>, Vec<Vec<u32>>, Vec<u32>)> {
    (5usize..40, any::<bool>()).prop_flat_map(|(nv, tri)| {
        let hi = if tri { 3 } else { 12.min(nv) };
        (
            Just(
                (0..nv + 2)
                    .map(|i| [i as f32, (i * i % 7) as f32, (i % 3) as f32])
                    .collect::<Vec<Point3>>(),
            ),
            prop::collection::vec(
                (
                    prop::sample::subsequence((0..nv as u32).collect::<Vec<_>>(), 3..=hi)
                        .prop_shuffle(),
                    0u8..8,
                ),
                0..80,
            )
            .prop_map(|fs| {
                let mut faces = Vec::new();
                for (f, d) in fs {
                    // d == 0: the same face twice (same direction);
                    // d == 1: also reversed (a fin with opposite twins).
                    if d == 0 {
                        faces.push(f.clone());
                    } else if d == 1 {
                        faces.push(f.iter().rev().copied().collect());
                    }
                    faces.push(f);
                }
                faces
            }),
            prop::collection::vec(0u32..3, 160),
        )
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn random_soups_match_the_frozen_builder((pos, faces, g) in soup()) {
        check(&pos, &faces, None);
        check(&pos, &faces, Some(&g[..faces.len()]));
    }

    #[test]
    fn grids_with_flips_and_duplicates_match((pos, faces) in grid_soup()) {
        check(&pos, &faces, None);
    }

    #[test]
    fn clean_nonmanifold_soups_match((pos, faces, g) in clean_nonmanifold_soup()) {
        check(&pos, &faces, None);
        check(&pos, &faces, Some(&g[..faces.len()]));
    }

    #[test]
    fn closed_triangle_meshes_with_edits_match((pos, faces) in torus_soup(), g in prop::collection::vec(0u32..2, 1024)) {
        check(&pos, &faces, None);
        check(&pos, &faces, Some(&g[..faces.len()]));
    }
}

#[cfg(feature = "modifiers")]
proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn tiled_build_equals_plain_build(
        (pos, faces, _) in soup(),
        tiles in 2usize..6,
        repaired in any::<bool>(),
    ) {
        // Repaired tiles (degenerate faces, repeats) take the fallback.
        let mut faces = faces;
        if repaired {
            faces.push(vec![0, 0, 1]);
        } else {
            faces.retain(|f| {
                let mut s = f.clone();
                s.sort_unstable();
                s.dedup();
                s.len() == f.len() && f.len() >= 3
            });
        }
        let nv = pos.len() as u32;
        let mut all_pos = Vec::new();
        let mut all_faces = Vec::new();
        for k in 0..tiles as u32 {
            all_pos.extend(pos.iter().map(|p| [p[0] + 3.0 * k as f32, p[1], p[2]]));
            all_faces.extend(faces.iter().map(|f| f.iter().map(|&v| v + k * nv).collect::<Vec<u32>>()));
        }
        let (c, o) = flat(&all_faces);
        let tiled = Mesh::from_flat_polygons_tiled(all_pos.clone(), &c, &o, tiles)
            .map(|(m, r)| (m, Some(r)));
        let plain = Mesh::from_flat_polygons(&all_pos, &c, &o).map(|(m, r)| (m, Some(r)));
        same(&tiled, &plain);
        // A soup that is not tiled (one corner moved) also matches.
        if c.len() > 3 {
            let mut c2 = c.clone();
            let last = c2.len() - 1;
            c2[last] = (c2[last] + 1) % all_pos.len() as u32;
            let tiled = Mesh::from_flat_polygons_tiled(all_pos.clone(), &c2, &o, tiles)
                .map(|(m, r)| (m, Some(r)));
            let plain = Mesh::from_flat_polygons(&all_pos, &c2, &o).map(|(m, r)| (m, Some(r)));
            same(&tiled, &plain);
        }
    }
}
