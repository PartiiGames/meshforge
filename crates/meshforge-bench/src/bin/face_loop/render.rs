//! Clay software rasteriser for the face sheets: orthographic, z-buffer,
//! per-pixel smooth normals (no textures), optional wireframe and dots.
//! Single-threaded and deterministic.

pub type V3 = [f32; 3];

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
pub fn normalize(a: V3) -> V3 {
    let l = len(a);
    if l > 0.0 {
        scale(a, 1.0 / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Vertex normals, area-weighted, shared by vertices at the same position
/// (so UV seams do not show in clay).
pub fn smooth_normals(pos: &[V3], tris: &[[u32; 3]]) -> Vec<V3> {
    let mut key: std::collections::HashMap<[u32; 3], usize> = std::collections::HashMap::new();
    let mut grp = Vec::with_capacity(pos.len());
    for p in pos {
        let n = key.len();
        grp.push(*key.entry(p.map(f32::to_bits)).or_insert(n));
    }
    let mut acc = vec![[0f32; 3]; key.len()];
    for t in tris {
        let [a, b, c] = t.map(|i| pos[i as usize]);
        let n = cross(sub(b, a), sub(c, a));
        for &i in t {
            let g = grp[i as usize];
            acc[g] = add(acc[g], n);
        }
    }
    grp.iter().map(|&g| normalize(acc[g])).collect()
}

#[derive(Clone, Copy)]
pub struct Camera {
    /// Yaw about +Y, degrees (0 = looking at the face from +Z).
    pub yaw: f32,
    pub center: V3,
    /// Model units per pixel.
    pub upp: f32,
}

impl Camera {
    pub fn view(&self, p: V3) -> V3 {
        let (s, c) = self.yaw.to_radians().sin_cos();
        let q = sub(p, self.center);
        [c * q[0] + s * q[2], q[1], -s * q[0] + c * q[2]]
    }
    pub fn rot(&self, n: V3) -> V3 {
        let (s, c) = self.yaw.to_radians().sin_cos();
        [c * n[0] + s * n[2], n[1], -s * n[0] + c * n[2]]
    }
}

pub struct Tile {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<[f32; 3]>,
    pub z: Vec<f32>,
    pub id: Vec<u32>,
}

impl Tile {
    pub fn new(w: usize, h: usize, bg: [f32; 3]) -> Self {
        Tile {
            w,
            h,
            rgb: vec![bg; w * h],
            z: vec![f32::NEG_INFINITY; w * h],
            id: vec![u32::MAX; w * h],
        }
    }

    fn to_screen(&self, cam: &Camera, p: V3) -> V3 {
        let v = cam.view(p);
        [
            self.w as f32 * 0.5 + v[0] / cam.upp,
            self.h as f32 * 0.5 - v[1] / cam.upp,
            v[2],
        ]
    }

    /// Clay render of `tris` (only those with `keep[t]`).
    pub fn clay(&mut self, cam: &Camera, pos: &[V3], tris: &[[u32; 3]], keep: &[bool]) {
        let nrm = smooth_normals(pos, tris);
        let key = normalize([-0.35, 0.45, 0.82]);
        let fill = normalize([0.7, -0.1, 0.5]);
        let rim = normalize([0.2, 0.6, -0.8]);
        let base = [0.80, 0.76, 0.71];
        for (ti, t) in tris.iter().enumerate() {
            if !keep[ti] {
                continue;
            }
            let s = t.map(|i| self.to_screen(cam, pos[i as usize]));
            let n = t.map(|i| cam.rot(nrm[i as usize]));
            let area = (s[1][0] - s[0][0]) * (s[2][1] - s[0][1])
                - (s[2][0] - s[0][0]) * (s[1][1] - s[0][1]);
            if area.abs() < 1e-12 {
                continue;
            }
            let x0 = s.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
            let x1 = (s.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max).ceil() as isize)
                .min(self.w as isize - 1);
            let y0 = s.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
            let y1 = (s.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max).ceil() as isize)
                .min(self.h as isize - 1);
            if x1 < 0 || y1 < 0 {
                continue;
            }
            for y in y0..=y1 as usize {
                for x in x0..=x1 as usize {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((s[1][0] - px) * (s[2][1] - py) - (s[2][0] - px) * (s[1][1] - py)) / area;
                    let w1 = ((s[2][0] - px) * (s[0][1] - py) - (s[0][0] - px) * (s[2][1] - py)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-5 || w1 < -1e-5 || w2 < -1e-5 {
                        continue;
                    }
                    let z = w0 * s[0][2] + w1 * s[1][2] + w2 * s[2][2];
                    let k = y * self.w + x;
                    if z <= self.z[k] {
                        continue;
                    }
                    self.z[k] = z;
                    self.id[k] = ti as u32;
                    let mut nn = normalize(add(add(scale(n[0], w0), scale(n[1], w1)), scale(n[2], w2)));
                    let mut dim = 1.0;
                    if nn[2] < 0.0 {
                        // Seen from behind (inside the mouth): flip and darken a little.
                        nn = scale(nn, -1.0);
                        dim = 0.8;
                    }
                    let l = 0.18
                        + 0.72 * dot(nn, key).max(0.0)
                        + 0.18 * dot(nn, fill).max(0.0)
                        + 0.22 * dot(nn, rim).max(0.0).powf(2.0);
                    self.rgb[k] = base.map(|c| (c * l * dim).min(1.0));
                }
            }
        }
    }

    /// Depth-tested lines over the clay.
    pub fn line(&mut self, cam: &Camera, a: V3, b: V3, col: [f32; 3], alpha: f32) {
        let (sa, sb) = (self.to_screen(cam, a), self.to_screen(cam, b));
        let steps = ((sb[0] - sa[0]).abs().max((sb[1] - sa[1]).abs()).ceil() as usize).max(1);
        let bias = 2.5 * cam.upp;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = sa[0] + (sb[0] - sa[0]) * t;
            let y = sa[1] + (sb[1] - sa[1]) * t;
            let z = sa[2] + (sb[2] - sa[2]) * t;
            if x < 0.0 || y < 0.0 || x >= self.w as f32 || y >= self.h as f32 {
                continue;
            }
            let k = y as usize * self.w + x as usize;
            if z + bias < self.z[k] {
                continue;
            }
            let c = &mut self.rgb[k];
            for d in 0..3 {
                c[d] = c[d] * (1.0 - alpha) + col[d] * alpha;
            }
        }
    }

    pub fn dot(&mut self, cam: &Camera, p: V3, r: i32, col: [f32; 3]) {
        let s = self.to_screen(cam, p);
        let bias = 3.0 * cam.upp;
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy > r * r {
                    continue;
                }
                let (x, y) = (s[0] as i32 + dx, s[1] as i32 + dy);
                if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
                    continue;
                }
                let k = y as usize * self.w + x as usize;
                if s[2] + bias < self.z[k] {
                    continue;
                }
                self.rgb[k] = col;
            }
        }
    }

    pub fn text(&mut self, x0: usize, y0: usize, sc: usize, s: &str, col: [f32; 3]) {
        let mut x = x0;
        for ch in s.chars() {
            let g = super::font::glyph(ch);
            for (r, bits) in g.iter().enumerate() {
                for c in 0..5 {
                    if bits & (1 << (4 - c)) != 0 {
                        for sy in 0..sc {
                            for sx in 0..sc {
                                let (px, py) = (x + c * sc + sx, y0 + r * sc + sy);
                                if px < self.w && py < self.h {
                                    self.rgb[py * self.w + px] = col;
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

/// Tiles in a grid (row-major), with a gap.
pub fn sheet(tiles: &[Tile], cols: usize, gap: usize, bg: [f32; 3]) -> (usize, usize, Vec<u8>) {
    let (tw, th) = (tiles[0].w, tiles[0].h);
    let rows = tiles.len().div_ceil(cols);
    let w = cols * tw + (cols + 1) * gap;
    let h = rows * th + (rows + 1) * gap;
    let bg8 = bg.map(|c| (c * 255.0) as u8);
    let mut out = vec![0u8; w * h * 3];
    for px in out.chunks_exact_mut(3) {
        px.copy_from_slice(&bg8);
    }
    for (i, t) in tiles.iter().enumerate() {
        let (r, c) = (i / cols, i % cols);
        let (ox, oy) = (gap + c * (tw + gap), gap + r * (th + gap));
        for y in 0..th {
            for x in 0..tw {
                let v = t.rgb[y * tw + x];
                let k = ((oy + y) * w + ox + x) * 3;
                for d in 0..3 {
                    out[k + d] = (v[d].clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
                }
            }
        }
    }
    (w, h, out)
}

/// 8-bit RGB PNG (Sub filter, zlib via miniz_oxide).
pub fn png(w: usize, h: usize, rgb: &[u8]) -> Vec<u8> {
    let mut table = [0u32; 256];
    for (n, e) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *e = c;
    }
    let chunk = |out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(ty);
        out.extend_from_slice(data);
        let mut c = 0xFFFF_FFFFu32;
        for &b in &out[start..] {
            c = table[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
        }
        out.extend_from_slice(&(c ^ 0xFFFF_FFFF).to_be_bytes());
    };
    let stride = w * 3;
    let mut raw = Vec::with_capacity((stride + 1) * h);
    for row in rgb.chunks_exact(stride) {
        raw.push(1);
        for i in 0..stride {
            let left = if i >= 3 { row[i - 3] } else { 0 };
            raw.push(row[i].wrapping_sub(left));
        }
    }
    let z = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}
