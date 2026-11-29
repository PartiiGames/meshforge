//! A small software renderer for hair council sheets: perspective camera,
//! z-buffer, alpha-tested textured hair cards with an anisotropic
//! (Kajiya-Kay style) highlight, Lambert skin and cloth in flat colours,
//! 2x2 supersampling. CPU only, deterministic.

use meshforge::hair::alpha::Texture;
use meshforge::math::{add, cross, dot, normalize, scale, sub, Point3, Vec3};

/// A pinhole camera.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Point3,
    pub target: Point3,
    pub up: Vec3,
    /// Vertical field of view, degrees.
    pub fov_deg: f32,
    pub width: usize,
    pub height: usize,
}

/// How a draw item is shaded.
#[derive(Clone, Copy)]
pub enum Shade<'a> {
    /// Lambert in the per-vertex colours (linear RGB).
    Diffuse,
    /// Alpha-tested hair: texture RGB times `tint` (linear), alpha from the
    /// texture's A against `cutoff`.
    Hair { tex: &'a Texture, tint: [f32; 3], cutoff: f32 },
}

/// One mesh to draw.
pub struct Item<'a> {
    pub pos: &'a [Point3],
    pub tris: &'a [[u32; 3]],
    /// Per-vertex UVs (hair).
    pub uvs: Option<&'a [[f32; 2]]>,
    /// Per-vertex linear colour (diffuse); `None`: `color`.
    pub colors: Option<&'a [[f32; 3]]>,
    pub color: [f32; 3],
    pub shade: Shade<'a>,
}

fn srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

/// sRGB byte to linear.
pub fn lin(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// `#rrggbb` to linear RGB.
pub fn hex_lin(s: &str) -> Option<[f32; 3]> {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok().map(|b| lin(b as f32 / 255.0));
    Some([v(0)?, v(2)?, v(4)?])
}

struct Proj {
    r: Vec3,
    u: Vec3,
    f: Vec3,
    eye: Point3,
    focal: f32,
    w: f32,
    h: f32,
}

impl Proj {
    fn new(c: &Camera, ss: usize) -> Proj {
        let f = normalize(sub(c.target, c.eye));
        let r = normalize(cross(f, c.up));
        let u = cross(r, f);
        let h = (c.height * ss) as f32;
        let focal = 0.5 * h / (0.5 * c.fov_deg.to_radians()).tan();
        Proj {
            r,
            u,
            f,
            eye: c.eye,
            focal,
            w: (c.width * ss) as f32,
            h,
        }
    }
    /// Screen x, y and view depth (positive in front).
    fn project(&self, p: Point3) -> [f32; 3] {
        let d = sub(p, self.eye);
        let z = dot(d, self.f);
        let zz = z.max(1e-4);
        [0.5 * self.w + self.focal * dot(d, self.r) / zz, 0.5 * self.h - self.focal * dot(d, self.u) / zz, z]
    }
}

fn smooth_normals(pos: &[Point3], tris: &[[u32; 3]]) -> Vec<Vec3> {
    let mut n = vec![[0.0f32; 3]; pos.len()];
    for t in tris {
        let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        let f = cross(sub(b, a), sub(c, a));
        for &v in t {
            n[v as usize] = add(n[v as usize], f);
        }
    }
    n.into_iter().map(normalize).collect()
}

/// Renders `items` and returns `width * height` RGB bytes.
pub fn render(cam: &Camera, items: &[Item], bg_top: [f32; 3], bg_bottom: [f32; 3]) -> Vec<u8> {
    const SS: usize = 2;
    let pj = Proj::new(cam, SS);
    let (w, h) = (cam.width * SS, cam.height * SS);
    let mut z = vec![f32::INFINITY; w * h];
    let mut col = vec![[0.0f32; 3]; w * h];
    for y in 0..h {
        let t = y as f32 / h as f32;
        let c = add(scale(bg_top, 1.0 - t), scale(bg_bottom, t));
        for x in 0..w {
            col[y * w + x] = c;
        }
    }
    let key = normalize([-0.45, 0.65, 0.6]);
    let fill = normalize([0.6, 0.2, 0.4]);
    let rim = normalize([0.0, 0.5, -1.0]);
    for it in items {
        let vn = smooth_normals(it.pos, it.tris);
        let sp: Vec<[f32; 3]> = it.pos.iter().map(|&p| pj.project(p)).collect();
        for t in it.tris {
            let (ia, ib, ic) = (t[0] as usize, t[1] as usize, t[2] as usize);
            let (a, b, c) = (sp[ia], sp[ib], sp[ic]);
            if a[2] <= 0.01 || b[2] <= 0.01 || c[2] <= 0.01 {
                continue;
            }
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-9 {
                continue;
            }
            let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i64;
            let x1 = a[0].max(b[0]).max(c[0]).ceil().min(w as f32 - 1.0) as i64;
            let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i64;
            let y1 = a[1].max(b[1]).max(c[1]).ceil().min(h as f32 - 1.0) as i64;
            if x1 < x0 || y1 < y0 {
                continue;
            }
            // Hair tangent: the direction of growing v on the triangle.
            let tan = match (it.uvs, &it.shade) {
                (Some(uv), Shade::Hair { .. }) => {
                    let (pa, pb, pc) = (it.pos[ia], it.pos[ib], it.pos[ic]);
                    let (ua, ub, uc) = (uv[ia], uv[ib], uv[ic]);
                    let (e1, e2) = (sub(pb, pa), sub(pc, pa));
                    let (d1, d2) = ([ub[0] - ua[0], ub[1] - ua[1]], [uc[0] - ua[0], uc[1] - ua[1]]);
                    let det = d1[0] * d2[1] - d2[0] * d1[1];
                    if det.abs() > 1e-12 {
                        normalize(scale(sub(scale(e2, d1[0]), scale(e1, d2[0])), 1.0 / det))
                    } else {
                        [0.0, -1.0, 0.0]
                    }
                }
                _ => [0.0, -1.0, 0.0],
            };
            let inv = 1.0 / area;
            for py in y0..=y1 {
                let fy = py as f32 + 0.5;
                for px in x0..=x1 {
                    let fx = px as f32 + 0.5;
                    let w0 = ((b[0] - fx) * (c[1] - fy) - (b[1] - fy) * (c[0] - fx)) * inv;
                    let w1 = ((c[0] - fx) * (a[1] - fy) - (c[1] - fy) * (a[0] - fx)) * inv;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    // Perspective-correct weights.
                    let (q0, q1, q2) = (w0 / a[2], w1 / b[2], w2 / c[2]);
                    let qs = q0 + q1 + q2;
                    let depth = 1.0 / qs;
                    let k = py as usize * w + px as usize;
                    if depth >= z[k] {
                        continue;
                    }
                    let (b0, b1, b2) = (q0 / qs, q1 / qs, q2 / qs);
                    let mix3 = |x: [f32; 3], y: [f32; 3], zz: [f32; 3]| add(add(scale(x, b0), scale(y, b1)), scale(zz, b2));
                    let p = mix3(it.pos[ia], it.pos[ib], it.pos[ic]);
                    let mut n = normalize(mix3(vn[ia], vn[ib], vn[ic]));
                    let view = normalize(sub(pj.eye, p));
                    if dot(n, view) < 0.0 {
                        n = scale(n, -1.0);
                    }
                    let shaded = match it.shade {
                        Shade::Diffuse => {
                            let base = match it.colors {
                                Some(cs) => mix3(cs[ia], cs[ib], cs[ic]),
                                None => it.color,
                            };
                            let l = 0.85 * dot(n, key).max(0.0) + 0.3 * dot(n, fill).max(0.0) + 0.25 * dot(n, rim).max(0.0) + 0.22;
                            scale(base, l)
                        }
                        Shade::Hair { tex, tint, cutoff } => {
                            let uv = it.uvs.map(|u| {
                                [u[ia][0] * b0 + u[ib][0] * b1 + u[ic][0] * b2, u[ia][1] * b0 + u[ib][1] * b1 + u[ic][1] * b2]
                            });
                            let uv = uv.unwrap_or([0.0, 0.0]);
                            if tex.alpha(uv) < cutoff {
                                continue;
                            }
                            let rgb = [lin(tex.sample(uv, 0)), lin(tex.sample(uv, 1)), lin(tex.sample(uv, 2))];
                            let base = [rgb[0] * tint[0], rgb[1] * tint[1], rgb[2] * tint[2]];
                            // Kajiya-Kay: diffuse from sin(T, L), specular
                            // from the half vector around the strand.
                            let sinl = |l: Vec3| (1.0 - dot(tan, l).powi(2)).max(0.0).sqrt();
                            let hk = normalize(add(key, view));
                            let spec = (1.0 - dot(tan, hk).powi(2)).max(0.0).powf(40.0);
                            let wrap = 0.5 + 0.5 * dot(n, key);
                            let l = 0.7 * sinl(key) * wrap + 0.25 * sinl(fill) + 0.2;
                            add(scale(base, l), scale([0.06, 0.055, 0.05], spec * wrap))
                        }
                    };
                    z[k] = depth;
                    col[k] = shaded;
                }
            }
        }
    }
    // Downsample.
    let mut out = vec![0u8; cam.width * cam.height * 3];
    for y in 0..cam.height {
        for x in 0..cam.width {
            let mut acc = [0.0f32; 3];
            for sy in 0..SS {
                for sx in 0..SS {
                    acc = add(acc, col[(y * SS + sy) * w + x * SS + sx]);
                }
            }
            let c = scale(acc, 1.0 / (SS * SS) as f32);
            for k in 0..3 {
                out[(y * cam.width + x) * 3 + k] = srgb(c[k]);
            }
        }
    }
    out
}

/// An RGB canvas for composing sheets.
pub struct Sheet {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

impl Sheet {
    pub fn new(w: usize, h: usize, bg: u8) -> Sheet {
        Sheet { w, h, rgb: vec![bg; w * h * 3] }
    }
    /// Pastes an image (`iw` x `ih` RGB) at (`x0`, `y0`).
    pub fn paste(&mut self, img: &[u8], iw: usize, ih: usize, x0: usize, y0: usize) {
        for y in 0..ih {
            if y0 + y >= self.h {
                break;
            }
            for x in 0..iw {
                if x0 + x >= self.w {
                    break;
                }
                let s = (y * iw + x) * 3;
                let d = ((y0 + y) * self.w + x0 + x) * 3;
                self.rgb[d..d + 3].copy_from_slice(&img[s..s + 3]);
            }
        }
    }
    /// Text in the 5x7 font.
    pub fn text(&mut self, x0: usize, y0: usize, sc: usize, s: &str, col: [u8; 3]) {
        let mut x = x0;
        for ch in s.chars() {
            let g = crate::render::font::glyph(ch);
            for (r, bits) in g.iter().enumerate() {
                for c in 0..5 {
                    if bits & (1 << (4 - c)) != 0 {
                        for sy in 0..sc {
                            for sx in 0..sc {
                                let (px, py) = (x + c * sc + sx, y0 + r * sc + sy);
                                if px < self.w && py < self.h {
                                    let d = (py * self.w + px) * 3;
                                    self.rgb[d..d + 3].copy_from_slice(&col);
                                }
                            }
                        }
                    }
                }
            }
            x += 6 * sc;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_an_opaque_quad_and_drops_alpha_holes() {
        let pos = vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]];
        let tris = vec![[0, 1, 2], [0, 2, 3]];
        let uvs = vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        let cam = Camera { eye: [0.0, 0.0, 5.0], target: [0.0; 3], up: [0.0, 1.0, 0.0], fov_deg: 40.0, width: 32, height: 32 };
        let red = Item { pos: &pos, tris: &tris, uvs: None, colors: None, color: [1.0, 0.0, 0.0], shade: Shade::Diffuse };
        let img = render(&cam, &[red], [0.0; 3], [0.0; 3]);
        let c = (16 * 32 + 16) * 3;
        assert!(img[c] > 100 && img[c + 1] < 20, "{:?}", &img[c..c + 3]);
        // A fully transparent texture: nothing drawn.
        let tex = Texture { width: 2, height: 2, rgba: vec![255, 255, 255, 0].repeat(4) };
        let hair = Item { pos: &pos, tris: &tris, uvs: Some(&uvs), colors: None, color: [1.0; 3], shade: Shade::Hair { tex: &tex, tint: [1.0; 3], cutoff: 0.33 } };
        let img = render(&cam, &[hair], [0.0; 3], [0.0; 3]);
        assert_eq!(&img[c..c + 3], &[0, 0, 0]);
        assert_eq!(hex_lin("#ffffff"), Some([1.0, 1.0, 1.0]));
    }
}
