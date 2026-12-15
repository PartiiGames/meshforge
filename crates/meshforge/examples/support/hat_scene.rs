//! The felt hat scene for the stiff-cloth runs (`cloth-hat` bench bin): a
//! modelled hat (crown + flat brim, ~5.3k vertices, ~5 mm edges) to drop
//! onto a head form, and its shape measures.
#![allow(dead_code)]

use meshforge::math::Point3;
use meshforge::ops::cloth::shape_metrics::{curvature_sign_changes, smooth_residual, VertexLine, RIPPLE_CURVATURE, RIPPLE_SMOOTHING};
use meshforge::Mesh;
use std::f32::consts::PI;

pub const SEG: usize = 128;
pub const BAND_R: f32 = 0.094;
pub const BRIM_W: f32 = 0.065;
pub const CROWN_H: f32 = 0.10;
pub const DOME: f32 = 0.012;
pub const HEAD_R: f32 = 0.10;

pub struct Hat {
    pub v: Vec<Point3>,
    pub f: Vec<Vec<u32>>,
    pub brim_edge: Vec<u32>,
    pub band: Vec<u32>,
    pub top: u32,
    /// First vertex and count of each ring, brim edge first.
    pub rings: Vec<(u32, usize)>,
    /// Rings 0..=nb are the brim (ring nb is the band), nb..=nb+nc the crown wall.
    pub nb: usize,
    pub nc: usize,
}

/// The hat with its band at height `zb`: rings along one path from the brim
/// edge to the crown's centre, so every face has the same winding.
pub fn hat(zb: f32) -> Hat {
    // (radius, z, segments) of each ring along the path.
    let mut rings: Vec<(f32, f32, usize)> = Vec::new();
    let nb = 12;
    for i in 0..=nb {
        rings.push((BAND_R + BRIM_W * (1.0 - i as f32 / nb as f32), zb, SEG));
    }
    let nc = 18;
    for i in 1..=nc {
        rings.push((BAND_R, zb + CROWN_H * i as f32 / nc as f32, SEG));
    }
    let zt = zb + CROWN_H;
    let nt = 16;
    for i in 1..nt {
        let r = BAND_R * (1.0 - i as f32 / nt as f32);
        let t = r / BAND_R;
        let seg = if t > 0.5 {
            SEG
        } else if t > 0.25 {
            SEG / 2
        } else if t > 0.13 {
            SEG / 4
        } else {
            SEG / 8
        };
        rings.push((r, zt + DOME * (1.0 - t * t), seg));
    }
    let mut v = Vec::new();
    let mut start = Vec::new();
    for &(r, z, n) in &rings {
        start.push(v.len() as u32);
        for j in 0..n {
            let a = 2.0 * PI * j as f32 / n as f32;
            v.push([r * a.cos(), r * a.sin(), z]);
        }
    }
    let top = v.len() as u32;
    v.push([0.0, 0.0, zt + DOME]);
    let mut f: Vec<Vec<u32>> = Vec::new();
    for k in 0..rings.len() - 1 {
        let (n0, n1) = (rings[k].2, rings[k + 1].2);
        let o = |j: usize| start[k] + (j % n0) as u32;
        let i = |j: usize| start[k + 1] + (j % n1) as u32;
        if n0 == n1 {
            for j in 0..n0 {
                f.push(vec![o(j), o(j + 1), i(j + 1), i(j)]);
            }
        } else {
            assert_eq!(n0, 2 * n1);
            for j in 0..n1 {
                f.push(vec![o(2 * j), o(2 * j + 1), i(j)]);
                f.push(vec![o(2 * j + 1), o(2 * j + 2), i(j + 1)]);
                f.push(vec![o(2 * j + 1), i(j + 1), i(j)]);
            }
        }
    }
    let k = rings.len() - 1;
    let n = rings[k].2;
    for j in 0..n {
        f.push(vec![
            start[k] + j as u32,
            start[k] + ((j + 1) % n) as u32,
            top,
        ]);
    }
    Hat {
        brim_edge: (0..SEG as u32).map(|j| start[0] + j).collect(),
        band: (0..SEG as u32).map(|j| start[nb] + j).collect(),
        rings: start.iter().zip(&rings).map(|(&s, r)| (s, r.2)).collect(),
        nb,
        nc,
        v,
        f,
        top,
    }
}


impl Hat {
    /// Vertices of the brim (rings 0..nb, the band excluded) and of the
    /// crown wall and top (the band ring up).
    pub fn regions(&self) -> (Vec<u32>, Vec<u32>) {
        let band = self.rings[self.nb].0;
        ((0..band).collect(), (band..self.v.len() as u32).collect())
    }

    /// Lines for ripples: brim rings and radial lines (every fourth
    /// column, edge to band), crown rings and meridians (band to the crown
    /// top edge).
    pub fn lines(&self) -> (Vec<VertexLine>, Vec<VertexLine>) {
        let ring = |k: usize| VertexLine { verts: (0..self.rings[k].1 as u32).map(|j| self.rings[k].0 + j).collect(), closed: true };
        let brim: Vec<VertexLine> = (0..self.nb)
            .map(ring)
            .chain((0..SEG as u32).step_by(4).map(|j| VertexLine { verts: (0..=self.nb).map(|k| self.rings[k].0 + j).collect(), closed: false }))
            .collect();
        let crown: Vec<VertexLine> = (self.nb + 1..=self.nb + self.nc)
            .map(ring)
            .chain((0..SEG as u32).step_by(4).map(|j| VertexLine { verts: (self.nb..=self.nb + self.nc).map(|k| self.rings[k].0 + j).collect(), closed: false }))
            .collect();
        (brim, crown)
    }
}

/// Shape measures of a hat frame (mm and counts).
#[derive(Clone, Debug, Default)]
pub struct HatShape {
    /// Brim droop: mean and max drop of the brim edge below the band's
    /// plane in the hat's own frame (band centroid to crown top).
    pub droop_mean: f32,
    pub droop_max: f32,
    pub brim_res_max: f32,
    pub brim_changes: usize,
    pub crown_res_max: f32,
    pub crown_changes: usize,
    /// Band stretch: mean band edge length over its rest length, minus 1.
    pub band_stretch: f32,
}

pub fn hat_shape(h: &Hat, mesh: &Mesh, rest: &[Point3], x: &[Point3]) -> HatShape {
    let sub = |a: Point3, b: Point3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: Point3, b: Point3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut c = [0.0f32; 3];
    for &v in &h.band {
        for i in 0..3 {
            c[i] += x[v as usize][i] / h.band.len() as f32;
        }
    }
    let ax = sub(x[h.top as usize], c);
    let l = dot(ax, ax).sqrt();
    let ax = [ax[0] / l, ax[1] / l, ax[2] / l];
    let (mut s, mut m) = (0.0f32, f32::NEG_INFINITY);
    for (&e, &b) in h.brim_edge.iter().zip(&h.band) {
        let drop = -dot(sub(x[e as usize], x[b as usize]), ax);
        s += drop;
        m = m.max(drop);
    }
    let (brim_v, crown_v) = h.regions();
    let (brim_l, crown_l) = h.lines();
    let res = |reg: &[u32]| smooth_residual(mesh, rest, x, reg, RIPPLE_SMOOTHING).1;
    let ch = |l: &[VertexLine]| curvature_sign_changes(mesh, rest, x, l, RIPPLE_CURVATURE).0;
    let band_len = |p: &[Point3]| {
        let n = h.band.len();
        (0..n).map(|k| {
            let d = sub(p[h.band[(k + 1) % n] as usize], p[h.band[k] as usize]);
            dot(d, d).sqrt()
        }).sum::<f32>()
    };
    HatShape {
        droop_mean: s / h.band.len() as f32 * 1e3,
        droop_max: m * 1e3,
        brim_res_max: res(&brim_v) * 1e3,
        brim_changes: ch(&brim_l),
        crown_res_max: res(&crown_v) * 1e3,
        crown_changes: ch(&crown_l),
        band_stretch: band_len(x) / band_len(rest) - 1.0,
    }
}
