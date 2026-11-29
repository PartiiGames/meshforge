//! Orthographic triangle rasteriser for the hair metrics and clay renders.

use crate::math::{cross, dot, normalize, sub, Point3, Vec3};

/// A named view of the head: camera looks along `fwd`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// From +Z (the face).
    Front,
    /// From -Z.
    Back,
    /// From +X.
    Side,
    /// From +Y, face towards the bottom of the image.
    Top,
}

impl View {
    /// Name for reports.
    pub fn name(self) -> &'static str {
        match self {
            View::Front => "front",
            View::Back => "back",
            View::Side => "side",
            View::Top => "top",
        }
    }

    fn basis(self) -> (Vec3, Vec3, Vec3) {
        let (f, up): (Vec3, Vec3) = match self {
            View::Front => ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
            View::Back => ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
            View::Side => ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            View::Top => ([0.0, -1.0, 0.0], [0.0, 0.0, -1.0]),
        };
        let r = normalize(cross(f, up));
        (r, cross(r, f), f)
    }
}

/// A square orthographic frame.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Pixels per side.
    pub res: usize,
    /// World point at the image centre.
    pub center: Point3,
    /// Half the world extent shown.
    pub half: f32,
    pub(crate) r: Vec3,
    pub(crate) u: Vec3,
    pub(crate) f: Vec3,
}

impl Frame {
    /// Frame on `center` showing `half` metres each way.
    pub fn new(view: View, center: Point3, half: f32, res: usize) -> Frame {
        let (r, u, f) = view.basis();
        Frame {
            res,
            center,
            half,
            r,
            u,
            f,
        }
    }

    /// Screen position (pixels, y down) and depth (larger = nearer).
    pub(crate) fn project(&self, p: Point3) -> [f32; 3] {
        let d = sub(p, self.center);
        let s = self.res as f32 / (2.0 * self.half);
        [
            self.res as f32 * 0.5 + dot(d, self.r) * s,
            self.res as f32 * 0.5 - dot(d, self.u) * s,
            -dot(d, self.f),
        ]
    }

    /// World area of one pixel (m^2).
    pub fn pixel_area(&self) -> f32 {
        let p = 2.0 * self.half / self.res as f32;
        p * p
    }

    /// World position of a pixel centre on the frame plane.
    pub(crate) fn unproject_xy(&self, x: usize, y: usize) -> Point3 {
        let s = (2.0 * self.half) / self.res as f32;
        let dx = (x as f32 + 0.5 - self.res as f32 * 0.5) * s;
        let dy = (self.res as f32 * 0.5 - (y as f32 + 0.5)) * s;
        [
            self.center[0] + self.r[0] * dx + self.u[0] * dy,
            self.center[1] + self.r[1] * dx + self.u[1] * dy,
            self.center[2] + self.r[2] * dx + self.u[2] * dy,
        ]
    }
}

/// Calls `frag(x, y, depth, bary)` for every pixel centre inside the
/// triangle (either winding).
pub(crate) fn raster(fr: &Frame, tri: [Point3; 3], mut frag: impl FnMut(usize, usize, f32, [f32; 3])) {
    let a = fr.project(tri[0]);
    let b = fr.project(tri[1]);
    let c = fr.project(tri[2]);
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-12 {
        return;
    }
    let n = fr.res as f32;
    let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as usize;
    let x1 = (a[0].max(b[0]).max(c[0]).ceil().min(n - 1.0)).max(0.0) as usize;
    let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as usize;
    let y1 = (a[1].max(b[1]).max(c[1]).ceil().min(n - 1.0)).max(0.0) as usize;
    if a[0].max(b[0]).max(c[0]) < 0.0 || a[1].max(b[1]).max(c[1]) < 0.0 {
        return;
    }
    let inv = 1.0 / area;
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) * inv;
            let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) * inv;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
            frag(x, y, z, [w0, w1, w2]);
        }
    }
}

/// Z-buffer with a layer tag, primitive id and barycentrics per pixel.
pub(crate) struct ZBuf {
    pub res: usize,
    pub z: Vec<f32>,
    pub tag: Vec<u8>,
    pub id: Vec<u32>,
    pub bary: Vec<[f32; 3]>,
}

impl ZBuf {
    pub(crate) fn new(res: usize) -> ZBuf {
        ZBuf {
            res,
            z: vec![f32::NEG_INFINITY; res * res],
            tag: vec![0; res * res],
            id: vec![u32::MAX; res * res],
            bary: vec![[0.0; 3]; res * res],
        }
    }

    /// Draws triangles with a tag and a depth bias (towards the camera).
    pub(crate) fn draw(&mut self, fr: &Frame, pos: &[Point3], tris: &[[u32; 3]], tag: u8, bias: f32) {
        for (i, t) in tris.iter().enumerate() {
            let p = t.map(|v| pos[v as usize]);
            raster(fr, p, |x, y, z, b| {
                let k = y * self.res + x;
                let z = z + bias;
                if z > self.z[k] {
                    self.z[k] = z;
                    self.tag[k] = tag;
                    self.id[k] = i as u32;
                    self.bary[k] = b;
                }
            });
        }
    }
}

/// A coloured triangle layer: positions, triangles, linear RGB.
pub type Layer<'a> = (&'a [Point3], &'a [[u32; 3]], [f32; 3]);

/// Clay render of coloured triangle layers from `view`: flat two-sided
/// Lambert with a headlight and a little ambient, on a light background.
/// Returns `res * res` RGB bytes framed on `frame`.
pub fn clay_render(frame: &Frame, layers: &[Layer]) -> Vec<u8> {
    let res = frame.res;
    let mut z = vec![f32::NEG_INFINITY; res * res];
    let mut rgb = vec![[0.95f32, 0.95, 0.95]; res * res];
    let light = normalize([0.35, 0.55, 0.0]);
    for (pos, tris, col) in layers {
        for t in tris.iter() {
            let p = t.map(|v| pos[v as usize]);
            let n = normalize(cross(sub(p[1], p[0]), sub(p[2], p[0])));
            let view = [-frame.f[0], -frame.f[1], -frame.f[2]];
            let hl = dot(n, view).abs();
            let l2 = dot(n, crate::math::add(light, view)).abs() * 0.5;
            let s = (0.25 + 0.6 * hl + 0.15 * l2).min(1.0);
            let c = [col[0] * s, col[1] * s, col[2] * s];
            raster(frame, p, |x, y, d, _| {
                let k = y * res + x;
                if d > z[k] {
                    z[k] = d;
                    rgb[k] = c;
                }
            });
        }
    }
    let mut out = Vec::with_capacity(res * res * 3);
    for c in rgb {
        for v in c {
            out.push((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    }
    out
}
