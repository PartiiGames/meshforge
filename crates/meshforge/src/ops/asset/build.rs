//! The shell builder the asset generators share: boxes, oriented boxes,
//! lathe solids, prisms and hand-made convex-faced solids, each a closed
//! shell whose faces are turned outward by its signed volume.

use super::{AssetMaterial, AssetOutput};
use crate::attr::{AttrData, AttrDomain, COLOR0, NORMAL};
use crate::mesh::Mesh;
use std::f32::consts::TAU;

type P3 = [f32; 3];

pub(super) fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Newell normal of a polygon (not normalised).
fn newell(pts: &[P3]) -> P3 {
    let mut n = [0.0f32; 3];
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    n
}

/// Box-projected UV of `p` on a face with normal `n` (metres).
fn box_uv(n: P3, p: P3) -> [f32; 2] {
    let (ax, ay, az) = (n[0].abs(), n[1].abs(), n[2].abs());
    if ay >= ax && ay >= az {
        [p[0], -p[2]]
    } else if ax >= az {
        [p[2], -p[1]]
    } else {
        [p[0], -p[1]]
    }
}

/// Accumulates parts. Faces are convex polygons, counter-clockwise from
/// outside once [`Builder::end_shell`] has run.
#[derive(Default)]
pub(crate) struct Builder {
    pos: Vec<P3>,
    faces: Vec<Vec<u32>>,
    /// Per face, its corner UVs.
    uvs: Vec<Vec<[f32; 2]>>,
    face_tags: Vec<u64>,
    face_mat: Vec<u8>,
    tags: Vec<&'static str>,
    mats: Vec<AssetMaterial>,
    cur_tags: u64,
    cur_mat: u8,
    /// The current material is wood: boards get their UVs along the grain,
    /// an own patch of the texture and an own tone.
    grain: bool,
    /// Per face: a tone its colour is multiplied by.
    tone: Vec<f32>,
    /// Per face: which shell it belongs to.
    face_shell: Vec<u32>,
    /// Per vertex: painted shading (missing: 1).
    shade: Vec<f32>,
    /// Per face: its corners' own normals (foliage).
    normals: Vec<Option<Vec<P3>>>,
    /// Largest edge chamfer of a box, metres (0: sharp boxes).
    pub(crate) bevel: f32,
    /// Offsets smaller than this would round away at the asset's place.
    pub(crate) min_feature: f32,
    /// Corners of two parts closer than this count as one.
    pub(crate) weld: f32,
    /// Boxes and posts are at least this thick from their middle (thin
    /// ones far from the origin would round flat).
    pub(crate) min_half: f32,
    /// Textured look: tones and shading as vertex colours, leaf cards.
    pub(crate) textured: bool,
    /// Foliage as cards for the cut-out leaf atlas.
    pub(crate) cards: bool,
    /// The version for a distance: sharp boxes and square posts; the kinds
    /// leave small parts out.
    pub(crate) far: bool,
    /// The current part stands for several boards of the near version: it
    /// gets their mean tone.
    pub(crate) mixed: bool,
    shell_start: usize,
    shells: usize,
    pub(crate) warnings: Vec<String>,
}

impl Builder {
    /// Starts a part: the shells added next carry `tags` and `mat`.
    pub(crate) fn part(&mut self, tags: &[&'static str], mat: AssetMaterial) {
        let mut bits = 0u64;
        for t in tags {
            let i = match self.tags.iter().position(|x| x == t) {
                Some(i) => i,
                None => {
                    self.tags.push(t);
                    self.tags.len() - 1
                }
            };
            bits |= 1 << i;
        }
        self.cur_tags = bits;
        self.mixed = false;
        self.grain = mat.name.starts_with("wood");
        self.cur_mat = match self.mats.iter().position(|m| m.name == mat.name) {
            Some(i) => i as u8,
            None => {
                self.mats.push(mat);
                (self.mats.len() - 1) as u8
            }
        };
    }

    fn verts(&mut self, pts: &[P3]) -> u32 {
        let base = self.pos.len() as u32;
        self.pos.extend_from_slice(pts);
        base
    }

    fn face_uv(&mut self, idx: Vec<u32>, uv: Vec<[f32; 2]>) {
        self.faces.push(idx);
        self.uvs.push(uv);
        self.face_tags.push(self.cur_tags);
        self.face_mat.push(self.cur_mat);
        self.face_shell.push(self.shells as u32);
        self.tone.push(1.0);
        self.normals.push(None);
    }

    /// A shift of the wood texture and a tone for the current shell, so
    /// neighbouring boards differ.
    fn board(&self) -> ([f32; 2], f32) {
        if !self.grain {
            return ([0.0; 2], 1.0);
        }
        let k = self.shells as f32;
        let fr = |x: f32| x - x.floor();
        (
            [fr(k * 0.618_034) * 1.2, fr(k * 0.414_214) * 0.6],
            if self.mixed {
                BOARDS_TONE
            } else {
                board_tone(k)
            },
        )
    }

    /// Multiplies the tone of the faces since `mark` by `k`.
    pub(crate) fn tone_since(&mut self, mark: usize, k: f32) {
        for t in &mut self.tone[mark..] {
            *t *= k;
        }
    }

    /// Gives the faces since `mark` the tone `f(face)`, counted from `mark`.
    pub(crate) fn tone_by(&mut self, mark: usize, f: impl Fn(usize) -> f32) {
        for (i, t) in self.tone[mark..].iter_mut().enumerate() {
            *t = f(i);
        }
    }

    /// Gives face `f` other tags and another material.
    pub(crate) fn dress(&mut self, f: usize, tags: &[&'static str], mat: AssetMaterial) {
        self.part(tags, mat);
        self.face_tags[f] = self.cur_tags;
        self.face_mat[f] = self.cur_mat;
    }

    /// A door or a window of the far version, one shell: a sloping `frame`
    /// around a flat `pane`. `outer` and `inner` are `[x0, x1, y0, y1]`, at
    /// `z0` in the wall and at `z1` in front of it.
    pub(crate) fn framed(
        &mut self,
        outer: [f32; 4],
        inner: [f32; 4],
        [z0, z1]: [f32; 2],
        tags: &[&'static str],
        [frame, pane]: [AssetMaterial; 2],
    ) {
        let ring = |[x0, x1, y0, y1]: [f32; 4], z: f32| {
            [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]]
        };
        let f0 = self.faces.len();
        self.part(tags, frame);
        self.mixed = true;
        self.solid(
            &[ring(outer, z0), ring(inner, z1)].concat(),
            &[
                &[4, 5, 6, 7],
                &[3, 2, 1, 0],
                &[0, 1, 5, 4],
                &[1, 2, 6, 5],
                &[2, 3, 7, 6],
                &[3, 0, 4, 7],
            ],
        );
        self.dress(f0, tags, pane);
        if self.grain {
            // Boards stand upright.
            let u = std::mem::take(&mut self.uvs[f0]);
            self.uvs[f0] = u.iter().map(|q| [q[1], q[0]]).collect();
        } else {
            self.tone[f0] = 1.0;
        }
    }

    /// Paints the vertices since `mark` with `f(position)` (0..=1).
    pub(crate) fn shade_since(&mut self, mark: usize, f: impl Fn(P3) -> f32) {
        self.shade.resize(self.pos.len(), 1.0);
        for (s, p) in self.shade[mark..].iter_mut().zip(&self.pos[mark..]) {
            *s *= f(*p).clamp(0.0, 1.0);
        }
    }

    /// Recomputes the UVs of the faces since `mark` as `[p.a, p.b]` with
    /// `a` along the horizontal of each face's plane and `b` down its slope
    /// (roof tiles run level whatever the pitch).
    pub(crate) fn slope_uvs_since(&mut self, mark: usize) {
        for f in mark..self.faces.len() {
            let pts: Vec<P3> = self.faces[f]
                .iter()
                .map(|&i| self.pos[i as usize])
                .collect();
            let n = newell(&pts);
            let h = (n[0] * n[0] + n[2] * n[2]).sqrt();
            if h <= 1e-3 * n[1].abs() {
                continue;
            }
            let a = [n[2] / h, 0.0, -n[0] / h];
            let b = norm(cross(a, n));
            self.uvs[f] = pts.iter().map(|&p| [dot(p, a), dot(p, b)]).collect();
        }
    }

    /// A face with box-projected UVs.
    fn face(&mut self, idx: Vec<u32>) {
        let pts: Vec<P3> = idx.iter().map(|&i| self.pos[i as usize]).collect();
        let n = newell(&pts);
        let uv = pts.iter().map(|&p| box_uv(n, p)).collect();
        self.face_uv(idx, uv);
    }

    /// Ends the shell begun after the previous one: if its signed volume
    /// is negative every face is reversed, so it faces outward.
    fn end_shell(&mut self) {
        let fs = self.shell_start..self.faces.len();
        // Signed volume in f64 about the shell's own first vertex: summing
        // f32 products about the world origin loses the sign of thin parts
        // far from it (a 1000 m house's roof slab, a 10 km crate's boards).
        let o = self.pos[self.faces[fs.start][0] as usize].map(f64::from);
        let rel = |i: u32| {
            let p = self.pos[i as usize];
            [p[0] as f64 - o[0], p[1] as f64 - o[1], p[2] as f64 - o[2]]
        };
        let mut vol = 0.0f64;
        for f in &self.faces[fs.clone()] {
            let p0 = rel(f[0]);
            for k in 1..f.len() - 1 {
                let (a, b) = (rel(f[k]), rel(f[k + 1]));
                let c = [
                    a[1] * b[2] - a[2] * b[1],
                    a[2] * b[0] - a[0] * b[2],
                    a[0] * b[1] - a[1] * b[0],
                ];
                vol += p0[0] * c[0] + p0[1] * c[1] + p0[2] * c[2];
            }
        }
        if vol < 0.0 {
            for i in fs {
                self.faces[i].reverse();
                self.uvs[i].reverse();
                if let Some(n) = &mut self.normals[i] {
                    n.reverse();
                }
            }
        }
        let (_, tone) = self.board();
        for t in &mut self.tone[self.shell_start..] {
            *t *= tone;
        }
        self.shell_start = self.faces.len();
        self.shells += 1;
    }

    /// Axis-aligned box from `min` to `max`.
    pub(crate) fn cuboid(&mut self, min: P3, max: P3) {
        let c = [
            0.5 * (min[0] + max[0]),
            0.5 * (min[1] + max[1]),
            0.5 * (min[2] + max[2]),
        ];
        let h = [
            0.5 * (max[0] - min[0]),
            0.5 * (max[1] - min[1]),
            0.5 * (max[2] - min[2]),
        ];
        self.obox(c, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], h);
    }

    /// Box centred at `c` with orthonormal `axes` and half extents `h`,
    /// its edges chamfered by up to `bevel` (sharp when that would round
    /// away). Wood runs its grain along the longest axis.
    pub(crate) fn obox(&mut self, c: P3, axes: [P3; 3], h: P3) {
        let h = h.map(|x| x.abs().max(self.min_half));
        let lo = h[0].min(h[1]).min(h[2]);
        let ch = if self.far {
            0.0
        } else {
            self.bevel.min(0.25 * lo)
        };
        let sharp = ch <= self.min_feature.max(2e-5 * h[0].max(h[1]).max(h[2]));
        let n = if sharp { 1 } else { 3 };
        let mut local: Vec<P3> = Vec::with_capacity(8 * n);
        for i in 0..8usize {
            for k in 0..n {
                local.push([0, 1, 2].map(|a| {
                    let e = if sharp || a == k { h[a] } else { h[a] - ch };
                    if i >> a & 1 == 1 {
                        e
                    } else {
                        -e
                    }
                }));
            }
        }
        let pts: Vec<P3> = local
            .iter()
            .map(|q| {
                [0, 1, 2].map(|k| c[k] + axes[0][k] * q[0] + axes[1][k] * q[1] + axes[2][k] * q[2])
            })
            .collect();
        let base = self.verts(&pts);
        let id = |i: usize, k: usize| (i * n + if sharp { 0 } else { k }) as u32;
        let mut faces: Vec<Vec<u32>> = Vec::with_capacity(26);
        for k in 0..3 {
            let (a, b) = (1usize << ((k + 1) % 3), 1usize << ((k + 2) % 3));
            for s in [0, 1usize << k] {
                let mut f = vec![id(s, k), id(s | a, k), id(s | a | b, k), id(s | b, k)];
                if s == 0 {
                    f.reverse();
                }
                faces.push(f);
            }
        }
        if !sharp {
            for k in 0..3 {
                let (ka, kb, hi) = ((k + 1) % 3, (k + 2) % 3, 1usize << k);
                for (sa, sb) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let i = sa << ka | sb << kb;
                    let mut f = vec![id(i, kb), id(i | hi, kb), id(i | hi, ka), id(i, ka)];
                    if sa != sb {
                        f.reverse();
                    }
                    faces.push(f);
                }
            }
            for i in 0..8usize {
                let mut f = vec![id(i, 0), id(i, 1), id(i, 2)];
                if i.count_ones() % 2 == 0 {
                    f.reverse();
                }
                faces.push(f);
            }
        }
        // The grain axis: the longest one.
        let g = if h[0] >= h[1] && h[0] >= h[2] {
            0
        } else if h[1] >= h[2] {
            1
        } else {
            2
        };
        let (off, _) = self.board();
        for f in faces {
            let idx: Vec<u32> = f.iter().map(|&i| base + i).collect();
            if !self.grain {
                self.face(idx);
                continue;
            }
            let lp: Vec<P3> = f.iter().map(|&i| local[i as usize]).collect();
            let nn = newell(&lp).map(f32::abs);
            let (a, b) = ((g + 1) % 3, (g + 2) % 3);
            // Across the grain: the other axis lying in the face.
            let (ua, va) = if nn[g] > nn[a] && nn[g] > nn[b] {
                (a, b)
            } else if nn[a] > nn[b] {
                (g, b)
            } else {
                (g, a)
            };
            let uv = lp
                .iter()
                .map(|q| [q[ua] + off[0], q[va] + off[1]])
                .collect();
            self.face_uv(idx, uv);
        }
        self.end_shell();
    }

    /// Closed skin over `sections` (rings with the same number of points,
    /// in order along the part), capped flat at both ends. UVs: `u` along
    /// the part, `v` around it, in metres.
    pub(crate) fn loft(&mut self, sections: &[Vec<P3>]) {
        let n = sections[0].len();
        let (off, _) = self.board();
        let mid = |r: &[P3]| {
            let k = 1.0 / n as f32;
            r.iter().fold([0.0f32; 3], |a, p| {
                [a[0] + p[0] * k, a[1] + p[1] * k, a[2] + p[2] * k]
            })
        };
        let mut around = vec![0.0f32; n + 1];
        let widest = sections
            .iter()
            .max_by(|a, b| {
                let l = |r: &[P3]| (0..n).map(|i| len3(sub(r[(i + 1) % n], r[i]))).sum::<f32>();
                l(a).total_cmp(&l(b))
            })
            .unwrap_or(&sections[0]);
        for i in 0..n {
            around[i + 1] = around[i] + len3(sub(widest[(i + 1) % n], widest[i]));
        }
        let base = self.verts(&sections.concat());
        let id = |s: usize, i: usize| base + (s * n + i % n) as u32;
        let mut u = off[0];
        for s in 0..sections.len() - 1 {
            let u1 = u + len3(sub(mid(&sections[s + 1]), mid(&sections[s])));
            for i in 0..n {
                let (v0, v1) = (around[i] + off[1], around[i + 1] + off[1]);
                self.face_uv(
                    vec![id(s, i), id(s, i + 1), id(s + 1, i + 1), id(s + 1, i)],
                    vec![[u, v0], [u, v1], [u1, v1], [u1, v0]],
                );
            }
            u = u1;
        }
        let last = sections.len() - 1;
        self.face((0..n).rev().map(|i| id(0, i)).collect());
        self.face((0..n).map(|i| id(last, i)).collect());
        self.end_shell();
    }

    /// A post with level ends through `at` (centre and half widths x, z),
    /// bottom to top, its long edges chamfered.
    pub(crate) fn post(&mut self, at: &[(P3, [f32; 2])]) {
        let thin = at.iter().fold(f32::MAX, |a, q| a.min(q.1[0]).min(q.1[1]));
        let sharp = 0.2 * thin.max(self.min_half) <= self.min_feature;
        self.post_cut(at, sharp || self.far);
    }

    /// [`Builder::post`], square (`sharp`) or chamfered.
    pub(crate) fn post_cut(&mut self, at: &[(P3, [f32; 2])], sharp: bool) {
        let secs: Vec<Vec<P3>> = at
            .iter()
            .map(|&(p, h)| {
                let h = h.map(|x| x.max(self.min_half));
                if sharp {
                    return [[1.0f32, -1.0f32], [1.0, 1.0], [-1.0, 1.0], [-1.0, -1.0]]
                        .iter()
                        .map(|d| [p[0] + d[0] * h[0], p[1], p[2] + d[1] * h[1]])
                        .collect();
                }
                let k = 0.28 * h[0].min(h[1]);
                [[1.0f32, 0.0f32], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]]
                    .iter()
                    .flat_map(|d| {
                        // The octagon's two corners on each side.
                        [-1.0f32, 1.0].map(|s| {
                            let x = d[0] * h[0] - d[1] * s * (h[0] - k);
                            let z = d[1] * h[1] + d[0] * s * (h[1] - k);
                            [p[0] + x, p[1], p[2] + z]
                        })
                    })
                    .collect()
            })
            .collect();
        self.loft(&secs);
    }

    /// A round rod through `path` with a radius per point and `n` sides.
    /// `side` must not be parallel to the path anywhere.
    pub(crate) fn tube(&mut self, path: &[P3], r: &[f32], n: usize, side: P3) {
        let m = path.len();
        let secs: Vec<Vec<P3>> = (0..m)
            .map(|i| {
                let t = dir(path[i.saturating_sub(1)], path[(i + 1).min(m - 1)]);
                let a = norm(cross(t, side));
                let b = cross(t, a);
                (0..n)
                    .map(|j| {
                        let (s, c) = sincos(TAU * j as f32 / n as f32);
                        [0, 1, 2].map(|k| path[i][k] + r[i] * (c * a[k] + s * b[k]))
                    })
                    .collect()
            })
            .collect();
        self.loft(&secs);
    }

    /// A round top of `boards` planks (an odd count) along x, radii `rx`
    /// and `rz`, from `y0` to `y1`, with chamfered seams between them.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn plank_disc(&mut self, rx: f32, rz: f32, y0: f32, y1: f32, boards: u32, seg: u32) {
        let gap = 0.004;
        let m = match (self.far, boards) {
            (true, 0..=3) => 4,
            (true, _) => 2,
            _ => ((seg as f32 / (2 * boards) as f32).ceil() as u32).max(1) * 2,
        };
        let c = 0.02f32.min(0.3 * (y1 - y0) / rx.max(rz));
        for j in 0..boards {
            let at = |k: u32| -1.0 + 2.0 * k as f32 / boards as f32;
            let z0 = if j == 0 { -1.0 } else { at(j) + gap };
            let z1 = if j + 1 == boards {
                1.0
            } else {
                at(j + 1) - gap
            };
            let (a0, a1) = (libm::asinf(z0), libm::asinf(z1));
            let mut ring: Vec<[f32; 2]> = Vec::new();
            let mut left: Vec<[f32; 2]> = Vec::new();
            for i in 0..=m {
                // The middle board's middle sample is exactly at z = 0.
                let (s, co) = sincos(a0 + (a1 - a0) * i as f32 / m as f32);
                let z = if i == 0 {
                    z0
                } else if i == m {
                    z1
                } else {
                    s
                };
                if co > 1e-3 {
                    ring.push([co, z]);
                    left.push([-co, z]);
                } else {
                    ring.push([0.0, z]);
                }
            }
            left.reverse();
            ring.extend(left);
            let lift = |y: f32, k: f32| -> Vec<P3> {
                ring.iter()
                    .map(|p| [p[0] * (1.0 - k) * rx, y, p[1].clamp(z0 + k, z1 - k) * rz])
                    .collect()
            };
            let (off, _) = self.board();
            let f0 = self.faces.len();
            if self.far {
                self.loft(&[lift(y0, 0.0), lift(y1, 0.0)]);
            } else {
                self.loft(&[lift(y0, 0.0), lift(y1 - c * rx.min(rz), 0.0), lift(y1, c)]);
            }
            // On the rim and its chamfer the grain runs around the edge.
            let rim = self.uvs[f0..].to_vec();
            self.grain_uvs(f0, [1.0, 0.0, 0.0], off);
            for (f, uv) in (f0..self.faces.len()).zip(rim) {
                let pts: Vec<P3> = self.faces[f]
                    .iter()
                    .map(|&i| self.pos[i as usize])
                    .collect();
                let n = newell(&pts);
                if n[1].abs() < 0.95 * len3(n) {
                    self.uvs[f] = uv.iter().map(|q| [q[1], q[0]]).collect();
                }
            }
        }
    }

    /// Lays the wood grain of the faces since `f0` along `axis` (unit),
    /// shifted by `off` in the texture.
    pub(crate) fn grain_uvs(&mut self, f0: usize, axis: P3, off: [f32; 2]) {
        for f in f0..self.faces.len() {
            let pts: Vec<P3> = self.faces[f]
                .iter()
                .map(|&i| self.pos[i as usize])
                .collect();
            let n = newell(&pts);
            let across = cross(axis, n);
            // End grain has no direction: any will do.
            let l = len3(across);
            if l <= 0.2 * len3(n) {
                continue;
            }
            let across = across.map(|x| x / l);
            self.uvs[f] = pts
                .iter()
                .map(|&p| [dot(p, axis) + off[0], dot(p, across) + off[1]])
                .collect();
        }
    }

    /// The texture shift of the shell added last.
    pub(crate) fn last_shift(&self) -> [f32; 2] {
        let k = self.shells.saturating_sub(1) as f32;
        let fr = |x: f32| x - x.floor();
        [fr(k * 0.618_034) * 1.2, fr(k * 0.414_214) * 0.6]
    }

    /// A leaf card: `half` its half width and height, centred at `c`, facing `n`,
    /// `up` the top of its picture; a closed lens (a low pyramid in
    /// front, a flat back), so it shows from both sides without a
    /// double-sided material. `rect` is its picture `[u0, v0, u1, v1]`;
    /// every corner's normal points away from `heart`.
    pub(crate) fn card(&mut self, c: P3, n: P3, up: P3, half: [f32; 2], rect: [f32; 4], heart: P3) {
        let a = norm(cross(up, n));
        let b = cross(n, a);
        let at = |x: f32, y: f32, z: f32| {
            [0, 1, 2].map(|k| c[k] + a[k] * x * half[0] + b[k] * y * half[1] + n[k] * z)
        };
        let lift = 0.22 * half[0].min(half[1]);
        let pts = [
            at(-1.0, -1.0, 0.0),
            at(1.0, -1.0, 0.0),
            at(1.0, 1.0, 0.0),
            at(-1.0, 1.0, 0.0),
            at(0.0, 0.0, lift),
        ];
        let uv = [
            [rect[0], rect[3]],
            [rect[2], rect[3]],
            [rect[2], rect[1]],
            [rect[0], rect[1]],
            [0.5 * (rect[0] + rect[2]), 0.5 * (rect[1] + rect[3])],
        ];
        let base = self.verts(&pts);
        for f in [
            &[0usize, 1, 4][..],
            &[1, 2, 4],
            &[2, 3, 4],
            &[3, 0, 4],
            &[3, 2, 1, 0],
        ] {
            self.face_uv(
                f.iter().map(|&i| base + i as u32).collect(),
                f.iter().map(|&i| uv[i]).collect(),
            );
            let last = self.normals.len() - 1;
            self.normals[last] = Some(f.iter().map(|&i| dir(heart, pts[i])).collect());
        }
        self.end_shell();
    }

    /// UVs of a frond: a [`Builder::loft`] begun at vertex `v0` and face
    /// `f0`, showing `rect` with `u` along it (`along` per section) and `v`
    /// across (`across` per point of a section).
    pub(crate) fn frond_uvs(
        &mut self,
        f0: usize,
        v0: usize,
        along: &[f32],
        across: &[f32],
        rect: [f32; 4],
    ) {
        let n = across.len();
        for f in f0..self.faces.len() {
            for (k, &v) in self.faces[f].iter().enumerate() {
                let i = v as usize - v0;
                let (s, a) = (along[i / n], across[i % n]);
                if f >= self.faces.len() - 2 {
                    // The ends show an empty corner of the picture.
                    let q = [0.01 + 0.02 * a, 0.01 + 0.01 * (i % n) as f32];
                    self.uvs[f][k] = [rect[0] + q[0], rect[1] + q[1]];
                    continue;
                }
                self.uvs[f][k] = [
                    rect[0] + (rect[2] - rect[0]) * s,
                    rect[1] + (rect[3] - rect[1]) * a,
                ];
            }
        }
    }

    /// Replaces the UVs of the faces since `mark` by `uv(face, vertex)`,
    /// faces counted from `mark`, vertices as in [`Builder::mark`].
    pub(crate) fn uv_by_vertex(&mut self, mark: usize, uv: impl Fn(usize, usize) -> [f32; 2]) {
        for f in mark..self.faces.len() {
            for (k, &v) in self.faces[f].iter().enumerate() {
                self.uvs[f][k] = uv(f - mark, v as usize);
            }
        }
    }

    /// Replaces the UVs of the faces since `mark` by `uv(position)`.
    pub(crate) fn uv_by_position(&mut self, mark: usize, uv: impl Fn(P3) -> [f32; 2]) {
        for f in mark..self.faces.len() {
            for (k, &v) in self.faces[f].iter().enumerate() {
                self.uvs[f][k] = uv(self.pos[v as usize]);
            }
        }
    }

    /// Normals pointing away from `heart` for the faces since `f0`.
    pub(crate) fn lit_from(&mut self, f0: usize, heart: P3) {
        for f in f0..self.faces.len() {
            let n = self.faces[f]
                .iter()
                .map(|&i| dir(heart, self.pos[i as usize]))
                .collect();
            self.normals[f] = Some(n);
        }
    }

    /// Normals of the corners of the faces since `f0`, by face counted from 0.
    pub(crate) fn normals_since(&mut self, f0: usize, of: impl Fn(usize) -> Option<Vec<P3>>) {
        for f in f0..self.faces.len() {
            self.normals[f] = of(f - f0);
        }
    }

    /// Normals for the faces since `f0`: smooth inside a `group`, with a
    /// sharp edge between two. A face without a group (a chamfer) takes the
    /// normals of the largest faces it touches, so it rounds the edge (not of
    /// one that looks the other way, like the underside at a stone's foot).
    pub(crate) fn group_normals(&mut self, f0: usize, group: impl Fn(usize) -> Option<usize>) {
        let own: Vec<P3> = self.faces[f0..]
            .iter()
            .map(|f| {
                let o = self.pos[f[0] as usize];
                newell(
                    &f.iter()
                        .map(|&i| sub(self.pos[i as usize], o))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let mut at: std::collections::HashMap<u32, Vec<usize>> = Default::default();
        for (i, f) in self.faces[f0..].iter().enumerate() {
            for &v in f {
                at.entry(v).or_default().push(i);
            }
        }
        for i in 0..own.len() {
            let ns = self.faces[f0 + i].iter().map(|v| {
                let near = &at[v];
                let n = match group(i) {
                    Some(g) => near
                        .iter()
                        .filter(|&&j| group(j) == Some(g))
                        .fold([0.0; 3], |a, &j| {
                            [a[0] + own[j][0], a[1] + own[j][1], a[2] + own[j][2]]
                        }),
                    None => near.iter().map(|&j| own[j]).fold([0.0; 3], |a, b| {
                        if len3(b) > len3(a) && dot(own[i], b) > 0.0 {
                            b
                        } else {
                            a
                        }
                    }),
                };
                if len3(n) > 0.0 {
                    norm(n)
                } else {
                    [0.0, 1.0, 0.0]
                }
            });
            self.normals[f0 + i] = Some(ns.collect());
        }
    }

    /// Replaces the UVs of the faces since `mark` by `uv(face, corner)`,
    /// both counted from 0.
    pub(crate) fn paint_since(&mut self, mark: usize, uv: impl Fn(usize, usize) -> [f32; 2]) {
        for f in mark..self.faces.len() {
            for (k, q) in self.uvs[f].iter_mut().enumerate() {
                *q = uv(f - mark, k);
            }
        }
    }

    /// Solid of revolution about the Y axis through (`cx`, `cz`): the
    /// `profile` is `[r, y]` points (all `r > 0`), scaled by `sx` / `sz`
    /// across. An open profile gets flat caps on both ends; a `closed_loop`
    /// profile makes a ring. Cylindrical UVs on the sides.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn lathe(
        &mut self,
        profile: &[[f32; 2]],
        segments: u32,
        closed_loop: bool,
        cx: f32,
        cz: f32,
        sx: f32,
        sz: f32,
    ) {
        let seg = segments as usize;
        let n = profile.len();
        let rmax = profile.iter().map(|p| p[0]).fold(0.0f32, f32::max);
        let (sn, cs): (Vec<f32>, Vec<f32>) = (0..seg)
            .map(|s| sincos(TAU * s as f32 / seg as f32))
            .unzip();
        let mut pts = Vec::with_capacity(n * seg);
        for p in profile {
            for s in 0..seg {
                pts.push([cx + p[0] * sx * sn[s], p[1], cz + p[0] * sz * cs[s]]);
            }
        }
        let base = self.verts(&pts);
        let id = |i: usize, s: usize| base + (i * seg + s % seg) as u32;
        // Arc length along the profile, for v.
        let mut vlen = vec![0.0f32; n + 1];
        for i in 0..n {
            let (a, b) = (profile[i], profile[(i + 1) % n]);
            vlen[i + 1] = vlen[i] + ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        }
        let circ = TAU * rmax * 0.5 * (sx + sz);
        let u = |s: usize| circ * s as f32 / seg as f32;
        let bands = if closed_loop { n } else { n - 1 };
        for i in 0..bands {
            let j = (i + 1) % n;
            for s in 0..seg {
                self.face_uv(
                    vec![id(i, s), id(i, s + 1), id(j, s + 1), id(j, s)],
                    vec![
                        [u(s), -vlen[i]],
                        [u(s + 1), -vlen[i]],
                        [u(s + 1), -vlen[i + 1]],
                        [u(s), -vlen[i + 1]],
                    ],
                );
            }
        }
        if !closed_loop {
            // Ring 0 reversed, ring n-1 forward: consistent with the bands
            // (end_shell turns the whole shell outward).
            self.face((0..seg).rev().map(|s| id(0, s)).collect());
            self.face((0..seg).map(|s| id(n - 1, s)).collect());
        }
        self.end_shell();
    }

    /// Prism along X from `x0` to `x1` over a polygon of `[z, y]` points;
    /// `caps` splits the end faces into convex pieces (indices into
    /// `profile`), or `None` when the polygon itself is convex.
    pub(crate) fn prism_x(
        &mut self,
        profile: &[[f32; 2]],
        caps: Option<&[&[usize]]>,
        x0: f32,
        x1: f32,
    ) {
        let mut pts: Vec<P3> = profile.iter().map(|p| [x0, p[1], p[0]]).collect();
        pts.extend(profile.iter().map(|p| [x1, p[1], p[0]]));
        self.prism(&pts, caps);
    }

    /// Prism along Z from `z0` to `z1` over a polygon of `[x, y]` points
    /// (`caps` as for [`Builder::prism_x`]).
    pub(crate) fn prism_z(
        &mut self,
        profile: &[[f32; 2]],
        caps: Option<&[&[usize]]>,
        z0: f32,
        z1: f32,
    ) {
        let mut pts: Vec<P3> = profile.iter().map(|p| [p[0], p[1], z0]).collect();
        pts.extend(profile.iter().map(|p| [p[0], p[1], z1]));
        self.prism(&pts, caps);
    }

    /// A prism from its two end polygons (`pts`: the first end's `n`
    /// points, then the second end's).
    fn prism(&mut self, pts: &[P3], caps: Option<&[&[usize]]>) {
        let n = pts.len() / 2;
        let base = self.verts(pts);
        let all: Vec<usize> = (0..n).collect();
        let pieces: Vec<&[usize]> = match caps {
            Some(c) => c.to_vec(),
            None => vec![&all],
        };
        for piece in &pieces {
            self.face(piece.iter().map(|&i| base + i as u32).collect());
            self.face(piece.iter().rev().map(|&i| base + (n + i) as u32).collect());
        }
        for i in 0..n {
            let j = (i + 1) % n;
            self.face(vec![
                base + j as u32,
                base + i as u32,
                base + (n + i) as u32,
                base + (n + j) as u32,
            ]);
        }
        self.end_shell();
    }

    /// A closed solid from points and convex faces (any consistent
    /// winding).
    pub(crate) fn solid(&mut self, pts: &[P3], faces: &[&[u32]]) {
        let base = self.verts(pts);
        for f in faces {
            self.face(f.iter().map(|&i| base + i).collect());
        }
        self.end_shell();
    }

    /// The corners of the triangles since `f0`.
    pub(crate) fn triangles_since(&self, f0: usize) -> Vec<[P3; 3]> {
        self.faces[f0..]
            .iter()
            .filter(|f| f.len() == 3)
            .map(|f| [f[0], f[1], f[2]].map(|v| self.pos[v as usize]))
            .collect()
    }

    /// A beam from `a` to `c` (its end faces centred on them): half
    /// height `hh` towards `up` (made square to the beam), half width `hw`
    /// across. `up` must not be parallel to the beam.
    pub(crate) fn beam(&mut self, a: P3, c: P3, up: P3, hh: f32, hw: f32) {
        let ax = dir(a, c);
        let side = norm(cross(ax, up));
        let up = cross(side, ax);
        let len = len3(sub(c, a));
        let mid = [
            0.5 * (a[0] + c[0]),
            0.5 * (a[1] + c[1]),
            0.5 * (a[2] + c[2]),
        ];
        self.obox(mid, [ax, up, side], [0.5 * len, hh, hw]);
    }

    /// Vertices added so far: a mark for [`Builder::map_from`].
    pub(crate) fn mark(&self) -> usize {
        self.pos.len()
    }

    /// Moves every vertex added since `mark` by `f`, which must keep
    /// orientation (a rotation, translation or shear: it keeps the winding
    /// `end_shell` chose; UVs stay as built).
    pub(crate) fn map_from(&mut self, mark: usize, f: impl Fn(P3) -> P3) {
        for p in &mut self.pos[mark..] {
            *p = f(*p);
        }
    }

    /// Faces added so far: a mark for [`Builder::fill_box_since`].
    pub(crate) fn face_mark(&self) -> usize {
        self.faces.len()
    }

    /// Scales and moves every vertex added since `vmark` so together they
    /// fill `[w, h, d]` exactly with their base centre at the origin (each
    /// axis scaled by a positive factor: the winding stays outward) and
    /// returns the scale used. UVs stay as built: see
    /// [`Builder::scale_uvs`] and [`Builder::box_uvs`].
    pub(crate) fn fill_box_since(&mut self, vmark: usize, fmark: usize, size: P3) -> P3 {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for p in &self.pos[vmark..] {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let s = [0, 1, 2].map(|k| size[k] / (hi[k] - lo[k]));
        let c = [0.5 * (lo[0] + hi[0]), lo[1], 0.5 * (lo[2] + hi[2])];
        for p in &mut self.pos[vmark..] {
            *p = [0, 1, 2].map(|k| (p[k] - c[k]) * s[k]);
        }
        for ns in self.normals[fmark..].iter_mut().flatten() {
            for n in ns {
                *n = norm([n[0] / s[0], n[1] / s[1], n[2] / s[2]]);
            }
        }
        s
    }

    /// Squeezes the asset into `size` (base centre at the origin) along
    /// the axes where it sticks out: extreme proportions push leaning
    /// parts past it.
    pub(crate) fn keep_inside(&mut self, size: P3) {
        for k in 0..3 {
            if size[k].is_nan() {
                continue;
            }
            let (min, max) = if k == 1 {
                (0.0, size[1])
            } else {
                (-0.5 * size[k], 0.5 * size[k])
            };
            let (lo, hi) = self
                .pos
                .iter()
                .fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[k]), h.max(p[k])));
            let tol = 1e-5 * size[k];
            if lo >= min - tol && hi <= max + tol {
                continue;
            }
            let (to0, to1) = (lo.max(min), hi.min(max));
            let s = (to1 - to0) / (hi - lo);
            for p in &mut self.pos {
                p[k] = to0 + (p[k] - lo) * s;
            }
        }
    }

    /// Moves corners of different parts that would weld together (closer
    /// than `weld`) apart: the later part's corner goes a
    /// little towards its own middle.
    pub(crate) fn separate(&mut self) {
        // Shell of every vertex: shells own runs of vertices, in order.
        let mut shell = vec![0u32; self.pos.len()];
        for (f, &s) in self.faces.iter().zip(&self.face_shell) {
            for &v in f {
                shell[v as usize] = s;
            }
        }
        let n = self.shells;
        let (mut mid, mut count) = (vec![[0.0f64; 3]; n], vec![0.0f64; n]);
        for (p, &s) in self.pos.iter().zip(&shell) {
            for k in 0..3 {
                mid[s as usize][k] += p[k] as f64;
            }
            count[s as usize] += 1.0;
        }
        let cell = self.weld as f64;
        for round in 0..8 {
            let key = |p: P3| p.map(|x| (x as f64 / cell).floor() as i64);
            let mut at: std::collections::HashMap<[i64; 3], u32> =
                std::collections::HashMap::with_capacity(self.pos.len());
            let mut moved = false;
            for v in 0..self.pos.len() {
                let (p, s) = (self.pos[v], shell[v]);
                let c = key(p);
                let hit = (0..27).any(|i| {
                    let q = [c[0] + i % 3 - 1, c[1] + i / 3 % 3 - 1, c[2] + i / 9 - 1];
                    at.get(&q).is_some_and(|&o| o != s)
                });
                if hit {
                    let m = mid[s as usize].map(|x| x / count[s as usize]);
                    let d = [0, 1, 2].map(|k| m[k] - p[k] as f64);
                    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                    let t = (3.0 * cell / l.max(1e-30)).min(0.02 * f64::from(1 << round.min(4)));
                    self.pos[v] = [0, 1, 2].map(|k| (p[k] as f64 + t * d[k]) as f32);
                    moved = true;
                }
                at.entry(key(self.pos[v])).or_insert(s);
            }
            if !moved {
                break;
            }
        }
    }

    /// Scales the UVs of `faces`.
    pub(crate) fn scale_uvs(&mut self, faces: std::ops::Range<usize>, k: [f32; 2]) {
        for q in self.uvs[faces].iter_mut().flatten() {
            *q = [q[0] * k[0], q[1] * k[1]];
        }
    }

    /// Swaps the UVs' axes of `faces`.
    pub(crate) fn turn_uvs(&mut self, faces: std::ops::Range<usize>) {
        for q in self.uvs[faces].iter_mut().flatten() {
            *q = [q[1], q[0]];
        }
    }

    /// Box-projects the UVs of `faces`, in metres.
    pub(crate) fn box_uvs(&mut self, faces: std::ops::Range<usize>) {
        for f in faces {
            let pts: Vec<P3> = self.faces[f]
                .iter()
                .map(|&i| self.pos[i as usize])
                .collect();
            let n = newell(&pts);
            self.uvs[f] = pts.iter().map(|&p| box_uv(n, p)).collect();
        }
    }

    /// Flat UVs (metres) for cut stone: faces that look the same way share
    /// one plane's axes, so nothing stretches on a slope and a facet has no
    /// seams inside. Each facet gets its own tone.
    pub(crate) fn facet_uvs(&mut self, faces: std::ops::Range<usize>) {
        let mut planes: Vec<P3> = Vec::new();
        for f in faces {
            let pts: Vec<P3> = self.faces[f]
                .iter()
                .map(|&i| self.pos[i as usize])
                .collect();
            let n = norm(newell(&pts));
            let i = planes
                .iter()
                .position(|&p| dot(p, n) > 0.86)
                .unwrap_or_else(|| {
                    planes.push(n);
                    planes.len() - 1
                });
            let n = planes[i];
            let level = if n[1].abs() > 0.9 {
                [0.0, 0.0, 1.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let u = norm(cross(level, n));
            let v = cross(n, u);
            self.uvs[f] = pts.iter().map(|&p| [dot(p, u), -dot(p, v)]).collect();
            let k = i as f32 * 0.618_034;
            self.tone[f] *= 0.93 + 0.07 * (k - k.floor());
        }
    }

    /// Flat UVs (metres) for the faces since `mark`: those of one `group` are
    /// projected on one plane, which looks the way they do on the whole; one
    /// that looks elsewhere, on its own.
    pub(crate) fn plane_uvs(&mut self, mark: usize, group: &[usize]) {
        let own: Vec<P3> = self.faces[mark..]
            .iter()
            .map(|f| {
                let o = self.pos[f[0] as usize];
                let pts: Vec<P3> = f.iter().map(|&i| sub(self.pos[i as usize], o)).collect();
                newell(&pts)
            })
            .collect();
        let mut sum = vec![[0.0f32; 3]; group.iter().max().map_or(0, |g| g + 1)];
        for (n, &g) in own.iter().zip(group) {
            sum[g] = [0, 1, 2].map(|k| sum[g][k] + n[k]);
        }
        for (i, &g) in group.iter().enumerate() {
            let (n, all) = (norm(own[i]), norm(sum[g]));
            let n = if dot(n, all) < 0.4 { n } else { all };
            let level = if n[1].abs() > 0.9 {
                [0.0, 0.0, 1.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let u = norm(cross(level, n));
            let v = cross(n, u);
            self.uvs[mark + i] = self.faces[mark + i]
                .iter()
                .map(|&i| self.pos[i as usize])
                .map(|p| [dot(p, u), -dot(p, v)])
                .collect();
        }
    }

    /// Builds the mesh, turned by `rotate_deg` about +Y and moved by
    /// `center`.
    pub(crate) fn finish(mut self, rotate_deg: f32, center: P3) -> AssetOutput {
        let mut mesh = Mesh::from_polygons(&self.pos, &self.faces).expect("asset shells are valid");
        let uvs: Vec<[f32; 2]> = std::mem::take(&mut self.uvs)
            .into_iter()
            .flatten()
            .collect();
        crate::primitives::assign_uvs(&mut mesh, &uvs);
        // Per corner, in face order like the UVs.
        let corners: Vec<usize> = mesh
            .faces()
            .flat_map(|f| {
                mesh.face_halfedges(f)
                    .map(|h| h.index())
                    .collect::<Vec<_>>()
            })
            .collect();
        if self.textured {
            // Tones and shading as vertex colours; the lowest part of the
            // asset is a little darker, where it meets the ground.
            let top = self.pos.iter().fold(0.0f32, |a, p| a.max(p[1]));
            self.shade_since(0, |p| {
                let t = (p[1] / (0.18 * top)).clamp(0.0, 1.0);
                0.72 + 0.28 * t * (2.0 - t)
            });
            let mut layer = vec![[1.0f32; 4]; mesh.halfedge_slots()];
            let mut at = corners.iter();
            for (f, idx) in self.faces.iter().enumerate() {
                for &v in idx {
                    let k = self.tone[f] * self.shade[v as usize];
                    layer[*at.next().expect("one per corner")] = [k, k, k, 1.0];
                }
            }
            let _ = mesh.set_attr(AttrDomain::Corner, COLOR0, AttrData::Vec4(layer));
        }
        let (s, c) = if rotate_deg == 0.0 {
            (0.0, 1.0)
        } else {
            sincos(rotate_deg.to_radians())
        };
        for p in mesh.positions_mut() {
            let (x, z) = (p[0] * c + p[2] * s, -p[0] * s + p[2] * c);
            *p = [x + center[0], p[1] + center[1], z + center[2]];
        }
        if self.normals.iter().any(Option::is_some) {
            // Foliage brings its own normals; everything else keeps the
            // auto smooth ones it would be exported with. Not
            // `shaded_corner_normals`: its `acos` is the platform's, and
            // the last bits differ between native and wasm32.
            crate::ops::ensure_shading(&mut mesh);
            let mut layer = crate::ops::weighted_normals(
                &mesh,
                &crate::ops::WeightedNormalOptions {
                    mode: crate::ops::WeightMode::CornerAngle,
                    keep_sharp: true,
                    ..Default::default()
                },
            );
            layer.resize(mesh.halfedge_slots(), [0.0, 1.0, 0.0]);
            let mut at = corners.iter();
            for (ns, idx) in self.normals.iter().zip(&self.faces) {
                for k in 0..idx.len() {
                    let h = *at.next().expect("one per corner");
                    if let Some(ns) = ns {
                        let n = ns[k];
                        layer[h] = [n[0] * c + n[2] * s, n[1], -n[0] * s + n[2] * c];
                    }
                }
            }
            let _ = mesh.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(layer));
        }
        AssetOutput {
            mesh,
            tags: self.tags,
            face_tags: self.face_tags,
            materials: self.mats,
            face_material: self.face_mat,
            shells: self.shells,
            warnings: self.warnings,
        }
    }
}

/// Tone of board `k`.
pub(crate) fn board_tone(k: f32) -> f32 {
    let x = k * 0.754_878;
    0.76 + 0.24 * (x - x.floor())
}

/// Mean of [`board_tone`].
pub(crate) const BOARDS_TONE: f32 = 0.88;

/// `b - a` normalised (for an oriented box's long axis).
pub(crate) fn dir(a: P3, b: P3) -> P3 {
    norm(sub(b, a))
}

/// Sine and cosine, the same bits on every platform.
pub(crate) fn sincos(t: f32) -> (f32, f32) {
    (libm::sinf(t), libm::cosf(t))
}

pub(super) fn dot(a: P3, b: P3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn len3(d: P3) -> f32 {
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

pub(crate) fn norm(d: P3) -> P3 {
    let l = len3(d);
    [d[0] / l, d[1] / l, d[2] / l]
}

pub(crate) fn cross(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Twice the area of a polygon, in f64 (tests: no zero-area faces).
#[cfg(test)]
pub(crate) fn newell_f64(pts: &[P3]) -> f64 {
    let mut n = [0.0f64; 3];
    for i in 0..pts.len() {
        let (a, b) = (
            pts[i].map(f64::from),
            pts[(i + 1) % pts.len()].map(f64::from),
        );
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
}
