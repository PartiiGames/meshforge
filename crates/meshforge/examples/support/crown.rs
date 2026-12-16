//! A soft crown sewn from flat gores with `sew_panels` (public API only),
//! shared by `examples/cloth_rest.rs` and `tests/cloth_rest.rs`: the
//! cloth-rest track's stand-in for a sewn cap, not the cap itself.
//!
//! The crown is a surface of revolution: a band circle of circumference
//! `circ` and a quarter-ellipse meridian of height `height`. Each of the
//! `panels` gores has the meridian as its centre line (arc length `L`) and,
//! at arc length `s` from the band, half-width `ρ(s)·α/2` (`ρ` the radius
//! there, `α = 2π / panels`): the interrupted sinusoidal gores of a globe
//! (J. P. Snyder, "Map Projections: A Working Manual", USGS Professional
//! Paper 1395, 1987, public domain). Placed on the dome by the same map.
#![allow(dead_code)]

use meshforge::ops::garment::{sew_panels, Finish, Panel, PanelEdge, Seam, Seg, Sewn};
use meshforge::{Mesh, Point3};

/// A sewn crown placed on its dome.
pub struct Crown {
    pub sewn: Sewn,
    /// Placed on the dome, band at y = 0, crown point up (+Y).
    pub mesh: Mesh,
    /// Band (bottom edge) vertices.
    pub band: Vec<u32>,
    /// The welded crown point.
    pub apex: u32,
    /// Seam vertices (on a side edge), crown point and band ends included.
    pub seam: Vec<u32>,
    /// Band radius and drafted crown height (m).
    pub radius: f64,
    pub height: f64,
}

/// Meridian samples: (arc length, radius, height) from the band (t = 0)
/// to the crown point (t = π/2).
fn meridian(r: f64, h: f64) -> Vec<(f64, f64, f64)> {
    let k = 4096;
    let mut out = Vec::with_capacity(k + 1);
    let mut s = 0.0;
    let mut last = (r, 0.0);
    for i in 0..=k {
        let t = std::f64::consts::FRAC_PI_2 * i as f64 / k as f64;
        let p = (r * t.cos(), h * t.sin());
        s += ((p.0 - last.0).powi(2) + (p.1 - last.1).powi(2)).sqrt();
        last = p;
        out.push((s, p.0, p.1));
    }
    out
}

/// Radius and height at arc length `s` (linear between samples).
fn at(m: &[(f64, f64, f64)], s: f64) -> (f64, f64) {
    let j = m.partition_point(|q| q.0 < s).clamp(1, m.len() - 1);
    let (a, b) = (m[j - 1], m[j]);
    let t = if b.0 > a.0 { ((s - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { 0.0 };
    (a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

/// A crown of `panels` gores, band circumference `circ`, crown height
/// `height`, meshed at `spacing` (all metres).
pub fn crown(circ: f64, height: f64, panels: usize, spacing: f64) -> Crown {
    let r = circ / std::f64::consts::TAU;
    let alpha = std::f64::consts::TAU / panels as f64;
    let m = meridian(r, height);
    let len = m[m.len() - 1].0;
    let w = |s: f64| at(&m, s).0 * alpha / 2.0;
    // Sides as polylines of 32 pieces (sew_panels samples them evenly),
    // at pattern height `v(s)`: halfway (`blend` 0.5) between the
    // sinusoidal gore (`v = s`: the side is longer than the meridian near
    // the crown point) and the true-length one (the side as long as the
    // meridian, `v' = sqrt(1 - w'²)`: the centre line short).
    let k = 32;
    let blend = 0.5;
    let fine = 4096;
    let mut vt = vec![0.0f64; fine + 1];
    for i in 1..=fine {
        let (s0, s1) = (len * (i - 1) as f64 / fine as f64, len * i as f64 / fine as f64);
        let dw = (w(s1) - w(s0)) / (s1 - s0);
        vt[i] = vt[i - 1] + (1.0 - dw * dw).max(0.0).sqrt() * (s1 - s0);
    }
    let vh = |s: f64| {
        let i = ((s / len * fine as f64).round() as usize).min(fine);
        (1.0 - blend) * s + blend * vt[i]
    };
    let top = vh(len);
    let side = |sign: f64| -> Vec<[f64; 2]> { (0..=k).map(|i| { let s = len * i as f64 / k as f64; [sign * w(s), vh(s)] }).collect() };
    let lines = |p: &[[f64; 2]]| p.windows(2).map(|q| Seg::Line(q[0], q[1])).collect::<Vec<_>>();
    let right = side(1.0);
    let mut left = side(-1.0);
    left.reverse();
    let gore = |i: usize| Panel {
        name: format!("gore{i}"),
        edges: vec![
            PanelEdge { name: "band".into(), segs: vec![Seg::Line([-w(0.0), 0.0], [w(0.0), 0.0])], finish: Finish::Hem },
            PanelEdge { name: "right".into(), segs: lines(&right), finish: Finish::Seam },
            PanelEdge { name: "left".into(), segs: lines(&left), finish: Finish::Seam },
        ],
    };
    let ps: Vec<Panel> = (0..panels).map(gore).collect();
    let seams: Vec<Seam> = (0..panels).map(|i| Seam { a: (i, 1), b: ((i + 1) % panels, 2) }).collect();
    let sewn = sew_panels(&ps, &seams, spacing).expect("the crown sews");
    // Place: pattern (u, s) of gore i -> azimuth i·α + (u / w(s))·α/2 on the
    // meridian at s.
    let mut pos: Vec<Point3> = vec![[0.0; 3]; sewn.vertex_count];
    for (v, &(p, i)) in sewn.home.iter().enumerate() {
        let q = sewn.panel_points[p as usize][i as usize];
        // Back from pattern height to meridian arc length (v is increasing).
        let (mut lo, mut hi) = (0.0, len);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if vh(mid) < q[1].min(top) { lo = mid } else { hi = mid }
        }
        let sm = 0.5 * (lo + hi);
        let (rho, y) = at(&m, sm);
        let ws = w(sm);
        let phi = p as f64 * alpha + if ws > 1e-9 { (q[0] / ws).clamp(-1.0, 1.0) * alpha / 2.0 } else { 0.0 };
        pos[v] = [(rho * phi.sin()) as f32, y as f32, (rho * phi.cos()) as f32];
    }
    let idx: Vec<u32> = sewn.triangles.iter().flatten().copied().collect();
    let mesh = Mesh::from_triangles(&pos, &idx).expect("the crown is a mesh");
    assert_eq!(mesh.vertex_slots(), sewn.vertex_count, "the crown welds cleanly");
    let pv = |p: usize, e: usize| -> Vec<u32> { sewn.edge_points[p][e].iter().map(|&i| sewn.panel_vertex[p][i as usize]).collect() };
    let mut band: Vec<u32> = (0..panels).flat_map(|p| pv(p, 0)).collect();
    band.sort_unstable();
    band.dedup();
    let mut seam: Vec<u32> = (0..panels).flat_map(|p| pv(p, 1)).collect();
    seam.sort_unstable();
    seam.dedup();
    let apex = *pv(0, 1).last().unwrap();
    Crown { sewn, mesh, band, apex, seam, radius: r, height }
}

/// The band's centre and unit normal (Newell's method over the band in
/// azimuth order about its centre; up for a crown standing on its band).
pub fn band_plane(c: &Crown, x: &[Point3]) -> (Point3, Point3) {
    let n = c.band.len() as f32;
    let mut o = [0.0f32; 3];
    for &v in &c.band {
        for k in 0..3 {
            o[k] += x[v as usize][k] / n;
        }
    }
    let mut ring: Vec<(f32, Point3)> = c.band.iter().map(|&v| { let p = x[v as usize]; ((p[0] - o[0]).atan2(p[2] - o[2]), p) }).collect();
    ring.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut nn = [0.0f32; 3];
    for i in 0..ring.len() {
        let (a, b) = (ring[i].1, ring[(i + 1) % ring.len()].1);
        nn[0] += (a[1] - b[1]) * (a[2] + b[2]);
        nn[1] += (a[2] - b[2]) * (a[0] + b[0]);
        nn[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let l = (nn[0] * nn[0] + nn[1] * nn[1] + nn[2] * nn[2]).sqrt();
    let mut nn = [nn[0] / l, nn[1] / l, nn[2] / l];
    if nn[1] < 0.0 {
        nn = [-nn[0], -nn[1], -nn[2]];
    }
    (o, nn)
}

/// Crown height: the crown point above the band's plane (m).
pub fn crown_height(c: &Crown, x: &[Point3]) -> f32 {
    let (o, nn) = band_plane(c, x);
    let p = x[c.apex as usize];
    (p[0] - o[0]) * nn[0] + (p[1] - o[1]) * nn[1] + (p[2] - o[2]) * nn[2]
}

/// The cloth's furthest point above the band's plane (m): the crown's top
/// even when the crown point has sunk below the panels around it.
pub fn top_height(c: &Crown, x: &[Point3]) -> f32 {
    let (o, nn) = band_plane(c, x);
    x.iter().map(|p| (p[0] - o[0]) * nn[0] + (p[1] - o[1]) * nn[1] + (p[2] - o[2]) * nn[2]).fold(f32::MIN, f32::max)
}

/// A head form for the crown: an ellipsoid of revolution centred on the
/// band, `radius - 3 mm` around and `top` high, as a closed UV sphere.
pub fn head(c: &Crown, top: f32) -> Mesh {
    let mut h = Mesh::uv_sphere(1.0, 64, 32);
    let rr = c.radius as f32 - 0.003;
    for q in h.positions_mut() {
        *q = [q[0] * rr, q[1] * top, q[2] * rr];
    }
    h
}
