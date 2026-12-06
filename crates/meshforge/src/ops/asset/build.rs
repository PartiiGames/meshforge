//! The shell builder the asset generators share: boxes, oriented boxes,
//! lathe solids, prisms and hand-made convex-faced solids, each a closed
//! shell whose faces are turned outward by its signed volume.

use super::{AssetMaterial, AssetOutput};
use crate::mesh::Mesh;
use std::f32::consts::PI;

type P3 = [f32; 3];

fn sub(a: P3, b: P3) -> P3 {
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
        self.cur_mat = match self.mats.iter().position(|m| m.name == mat.name) {
            Some(i) => i as u8,
            None => {
                self.mats.push(mat);
                (self.mats.len() - 1) as u8
            }
        };
    }

    /// Adds `tag` to the faces `first..` of the current shell (e.g. a
    /// barrel's lid on its top cap).
    fn tag_faces(&mut self, first: usize, count: usize, tag: &'static str) {
        let i = match self.tags.iter().position(|x| *x == tag) {
            Some(i) => i,
            None => {
                self.tags.push(tag);
                self.tags.len() - 1
            }
        };
        for t in &mut self.face_tags[first..first + count] {
            *t |= 1 << i;
        }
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
            }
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

    /// Box centred at `c` with orthonormal `axes` and half extents `h`.
    pub(crate) fn obox(&mut self, c: P3, axes: [P3; 3], h: P3) {
        let corner = |i: usize| {
            let s = |b: usize, k: usize| if i & b != 0 { h[k] } else { -h[k] };
            let (a, b2, d) = (s(1, 0), s(2, 1), s(4, 2));
            [
                c[0] + axes[0][0] * a + axes[1][0] * b2 + axes[2][0] * d,
                c[1] + axes[0][1] * a + axes[1][1] * b2 + axes[2][1] * d,
                c[2] + axes[0][2] * a + axes[1][2] * b2 + axes[2][2] * d,
            ]
        };
        let pts: Vec<P3> = (0..8).map(corner).collect();
        let base = self.verts(&pts);
        for f in [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ] {
            self.face(f.iter().map(|&k| base + k).collect());
        }
        self.end_shell();
    }

    /// Solid of revolution about the Y axis through (`cx`, `cz`): the
    /// `profile` is `[r, y]` points (all `r > 0`), scaled by `sx` / `sz`
    /// across. An open profile gets flat caps on both ends; a `closed_loop`
    /// profile makes a ring. Cylindrical UVs on the sides. Returns the
    /// face index range of the top cap (open profiles only).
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
    ) -> Option<usize> {
        let seg = segments as usize;
        let n = profile.len();
        let rmax = profile.iter().map(|p| p[0]).fold(0.0f32, f32::max);
        let (sn, cs): (Vec<f32>, Vec<f32>) = (0..seg)
            .map(|s| {
                let t = 2.0 * PI * s as f32 / seg as f32;
                (t.sin(), t.cos())
            })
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
        let circ = 2.0 * PI * rmax * 0.5 * (sx + sz);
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
        let mut top = None;
        if !closed_loop {
            // Ring 0 reversed, ring n-1 forward: consistent with the bands
            // (end_shell turns the whole shell outward).
            let first_up = profile[n - 1][1] >= profile[0][1];
            if !first_up {
                top = Some(self.faces.len());
            }
            self.face((0..seg).rev().map(|s| id(0, s)).collect());
            if first_up {
                top = Some(self.faces.len());
            }
            self.face((0..seg).map(|s| id(n - 1, s)).collect());
        }
        self.end_shell();
        top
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
    /// axis scaled by a positive factor: the winding stays outward), then
    /// box-projects the UVs of the faces since `fmark` again, in metres.
    pub(crate) fn fill_box_since(&mut self, vmark: usize, fmark: usize, size: P3) {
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
        for f in fmark..self.faces.len() {
            let pts: Vec<P3> = self.faces[f]
                .iter()
                .map(|&i| self.pos[i as usize])
                .collect();
            let n = newell(&pts);
            self.uvs[f] = pts.iter().map(|&p| box_uv(n, p)).collect();
        }
    }

    /// Tags the top cap a [`Builder::lathe`] reported.
    pub(crate) fn tag_face(&mut self, face: usize, tag: &'static str) {
        self.tag_faces(face, 1, tag);
    }

    /// Builds the mesh, turned by `rotate_deg` about +Y and moved by
    /// `center`.
    pub(crate) fn finish(self, rotate_deg: f32, center: P3) -> AssetOutput {
        let mut mesh = Mesh::from_polygons(&self.pos, &self.faces).expect("asset shells are valid");
        let uvs: Vec<[f32; 2]> = self.uvs.into_iter().flatten().collect();
        crate::primitives::assign_uvs(&mut mesh, &uvs);
        let (s, c) = if rotate_deg == 0.0 {
            (0.0, 1.0)
        } else {
            let t = rotate_deg.to_radians();
            (t.sin(), t.cos())
        };
        for p in mesh.positions_mut() {
            let (x, z) = (p[0] * c + p[2] * s, -p[0] * s + p[2] * c);
            *p = [x + center[0], p[1] + center[1], z + center[2]];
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

/// `b - a` normalised (for an oriented box's long axis).
pub(crate) fn dir(a: P3, b: P3) -> P3 {
    norm(sub(b, a))
}

fn len3(d: P3) -> f32 {
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

fn norm(d: P3) -> P3 {
    let l = len3(d);
    [d[0] / l, d[1] / l, d[2] / l]
}

fn cross(a: P3, b: P3) -> P3 {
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
