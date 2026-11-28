//! Close-up renders: a pure-Rust port of the z-buffer rasteriser in
//! `scripts/w5_render.py` (orthographic, flat two-sided Lambert headlight,
//! skin and base-layer colours), with the same regions and views as
//! `w5_render_dump`. Columns sit side by side, labelled A (hlab) / B (ours);
//! each column is the whole figure in the pose on top, then the close-ups.
//!
//! Clothing rule (owner's, enforced here): the WHOLE fused mesh is always
//! drawn (skin and base layer together). A body without base-layer
//! triangles, or an overview with no base-layer pixels, is refused; the
//! skin is never drawn alone.

use meshforge::math::{cross, dot, normalize, sub, Mat4};
use meshforge::Point3;

const SKIN: [f32; 3] = [0.80, 0.66, 0.56];
const BASE: [f32; 3] = [0.36, 0.43, 0.56];
const BG: [f32; 3] = [0.95, 0.95, 0.95];

pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 3]>,
}

impl Img {
    fn new(w: usize, h: usize, c: [f32; 3]) -> Img {
        Img {
            w,
            h,
            px: vec![c; w * h],
        }
    }
}

fn look_basis(view: [f32; 3]) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let f = normalize(view);
    let mut up = [0.0, 1.0, 0.0];
    if dot(f, up).abs() > 0.95 {
        up = [0.0, 0.0, -1.0];
    }
    let r = normalize(cross(f, up));
    let u = cross(r, f);
    (r, u, f)
}

/// One panel. Returns the image and the number of base-layer pixels.
pub fn panel(
    pos: &[Point3],
    tris: &[[u32; 3]],
    part: &[u8],
    center: Point3,
    view: [f32; 3],
    half: f32,
    (w, h): (usize, usize),
) -> (Img, usize) {
    let (r, u, f) = look_basis(view);
    let s = (h as f32 / 2.0) / half;
    let proj: Vec<[f32; 3]> = pos
        .iter()
        .map(|&p| {
            let d = sub(p, center);
            [
                w as f32 / 2.0 + dot(d, r) * s,
                h as f32 / 2.0 - dot(d, u) * s,
                dot(d, f),
            ]
        })
        .collect();
    let mut img = Img::new(w, h, BG);
    let mut z = vec![f32::INFINITY; w * h];
    let mut idx = vec![255u8; w * h];
    for (t, tri) in tris.iter().enumerate() {
        let [a, b, c] = tri.map(|i| proj[i as usize]);
        let (pa, pb, pc) = (
            pos[tri[0] as usize],
            pos[tri[1] as usize],
            pos[tri[2] as usize],
        );
        let n = normalize(cross(sub(pb, pa), sub(pc, pa)));
        let shade = dot(n, f).abs();
        let base = if part[t] == 0 { SKIN } else { BASE };
        let col = base.map(|x| x * (0.25 + 0.75 * shade));
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i64;
        let x1 = (a[0].max(b[0]).max(c[0]).ceil() as i64).min(w as i64 - 1);
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i64;
        let y1 = (a[1].max(b[1]).max(c[1]).ceil() as i64).min(h as i64 - 1);
        if x0 > x1 || y0 > y1 {
            continue;
        }
        let den = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
        if den.abs() < 1e-12 {
            continue;
        }
        for y in y0..=y1 {
            let gy = y as f32 + 0.5;
            for x in x0..=x1 {
                let gx = x as f32 + 0.5;
                let l0 = ((b[1] - c[1]) * (gx - c[0]) + (c[0] - b[0]) * (gy - c[1])) / den;
                let l1 = ((c[1] - a[1]) * (gx - c[0]) + (a[0] - c[0]) * (gy - c[1])) / den;
                let l2 = 1.0 - l0 - l1;
                if l0 < 0.0 || l1 < 0.0 || l2 < 0.0 {
                    continue;
                }
                let zz = l0 * a[2] + l1 * b[2] + l2 * c[2];
                let k = y as usize * w + x as usize;
                if zz < z[k] {
                    z[k] = zz;
                    img.px[k] = col;
                    idx[k] = part[t];
                }
            }
        }
    }
    let base_px = idx.iter().filter(|&&p| p == 1).count();
    (img, base_px)
}

/// Close-up region of a pose: (name, center, views, half height).
pub fn region(
    pose: &str,
    posed: &[Mat4],
    find: &dyn Fn(&str) -> Option<usize>,
) -> Option<(&'static str, Point3, Vec<[f32; 3]>, f32)> {
    let jp = |n: &str| find(n).map(|j| [posed[j][12], posed[j][13], posed[j][14]]);
    Some(match pose {
        "test_arms_overhead" => (
            "left shoulder",
            jp("LeftArm")?,
            vec![[0.0, 0.0, -1.0], [-1.0, 0.0, 0.0]],
            0.17,
        ),
        "test_forearm_twist" => {
            let (a, b) = (jp("LeftForeArm")?, jp("LeftHand")?);
            (
                "left forearm",
                [
                    0.5 * (a[0] + b[0]),
                    0.5 * (a[1] + b[1]),
                    0.5 * (a[2] + b[2]),
                ],
                vec![[0.0, 0.0, -1.0], [0.0, -1.0, 0.0]],
                0.15,
            )
        }
        _ => {
            let (h, i1, p1) = (
                jp("LeftHand")?,
                jp("LeftHandIndex1")?,
                jp("LeftHandPinky1")?,
            );
            let n = normalize(cross(sub(i1, h), sub(p1, h)));
            let across = normalize(sub(i1, p1));
            (
                "left fist",
                jp("LeftHandMiddle1")?,
                vec![n, [-n[0], -n[1], -n[2]], across],
                0.065,
            )
        }
    })
}

const FONT: [(char, [&str; 7]); 2] = [
    (
        'A',
        [
            "01110", "10001", "10001", "11111", "10001", "10001", "10001",
        ],
    ),
    (
        'B',
        [
            "11110", "10001", "10001", "11110", "10001", "10001", "11110",
        ],
    ),
];

fn label(img: &mut Img, ch: char, x: usize, y: usize, sc: usize) {
    let Some((_, g)) = FONT.iter().find(|f| f.0 == ch) else {
        return;
    };
    for (r, row) in g.iter().enumerate() {
        for (c, bit) in row.bytes().enumerate() {
            if bit == b'1' {
                for yy in y + r * sc..y + (r + 1) * sc {
                    for xx in x + c * sc..x + (c + 1) * sc {
                        if xx < img.w && yy < img.h {
                            img.px[yy * img.w + xx] = [0.1; 3];
                        }
                    }
                }
            }
        }
    }
}

/// Columns side by side: per column (label, posed positions), the overview
/// then each close-up view. Refuses (Err) a mesh without its base layer.
pub fn sheet(
    cols: &[(char, Vec<Point3>)],
    tris: &[[u32; 3]],
    part: &[u8],
    center: Point3,
    views: &[[f32; 3]],
    half: f32,
    size: (usize, usize),
) -> Result<Img, String> {
    if !part.contains(&1) || !part.contains(&0) {
        return Err("refused: the mesh lacks its base layer (or the body); never rendered".into());
    }
    let (w, h) = size;
    let rows = 1 + views.len();
    let sep = 8;
    let tw = cols.len() * w + (cols.len().saturating_sub(1)) * sep;
    let mut out = Img::new(tw, rows * h, [0.6; 3]);
    for (ci, (name, pc)) in cols.iter().enumerate() {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for p in pc {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let ext = (0..3).map(|k| hi[k] - lo[k]).fold(0f32, f32::max);
        let mid = [0, 1, 2].map(|k| 0.5 * (lo[k] + hi[k]));
        let mut panels = Vec::with_capacity(rows);
        let (ov, base_px) = panel(pc, tris, part, mid, views[0], 0.55 * ext, size);
        if base_px == 0 {
            return Err("refused: base layer not visible in the overview".into());
        }
        panels.push(ov);
        for &v in views {
            panels.push(panel(pc, tris, part, center, v, half, size).0);
        }
        let x0 = ci * (w + sep);
        for (ri, p) in panels.iter().enumerate() {
            for y in 0..h {
                let d = (ri * h + y) * tw + x0;
                out.px[d..d + w].copy_from_slice(&p.px[y * w..(y + 1) * w]);
            }
        }
        label(&mut out, *name, x0 + 12, 12, 6);
    }
    Ok(out)
}

fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::LazyLock<[u32; 256]> = std::sync::LazyLock::new(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *e = c;
        }
        t
    });
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

/// 8-bit RGB PNG.
pub fn png(img: &Img) -> Vec<u8> {
    let mut raw = Vec::with_capacity(img.h * (1 + 3 * img.w));
    for y in 0..img.h {
        raw.push(0);
        for p in &img.px[y * img.w..(y + 1) * img.w] {
            raw.extend(p.map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8));
        }
    }
    let z = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |t: &[u8], d: &[u8]| {
        out.extend((d.len() as u32).to_be_bytes());
        let mut c = t.to_vec();
        c.extend_from_slice(d);
        out.extend_from_slice(&c);
        out.extend(crc32(&c).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend((img.w as u32).to_be_bytes());
    ihdr.extend((img.h as u32).to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_png_spec_value() {
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }

    fn quad(z: f32, part: u8) -> (Vec<Point3>, Vec<[u32; 3]>, Vec<u8>) {
        (
            vec![
                [-1.0, -1.0, z],
                [1.0, -1.0, z],
                [1.0, 1.0, z],
                [-1.0, 1.0, z],
            ],
            vec![[0, 1, 2], [0, 2, 3]],
            vec![part, part],
        )
    }

    #[test]
    fn nearer_triangles_win_and_base_pixels_are_counted() {
        let (mut p, mut t, mut part) = quad(0.0, 0);
        let (p2, t2, part2) = quad(-0.5, 1);
        let o = p.len() as u32;
        p.extend(p2.iter().map(|q| [q[0] * 0.5, q[1] * 0.5, q[2]]));
        t.extend(t2.iter().map(|x| x.map(|i| i + o)));
        part.extend(part2);
        // Camera looks along +z: z = -0.5 is nearer.
        let (img, base) = panel(&p, &t, &part, [0.0; 3], [0.0, 0.0, 1.0], 1.0, (64, 64));
        assert!(base > 200 && base < 64 * 64 / 2, "{base}");
        let c = img.px[32 * 64 + 32];
        assert!((c[2] - BASE[2]).abs() < 0.01, "{c:?}");
        let png = png(&img);
        assert_eq!(&png[1..4], b"PNG");
    }

    #[test]
    fn a_mesh_without_its_base_layer_is_refused() {
        let (p, t, part) = quad(0.0, 0);
        let r = sheet(
            &[('B', p)],
            &t,
            &part,
            [0.0; 3],
            &[[0.0, 0.0, 1.0]],
            1.0,
            (64, 64),
        );
        assert!(r.is_err());
    }
}
